//! The controls of the pre-roll and the post-roll.
use super::super::tools::tests::Window;
use super::*;
use egui::{Event, Key, Modifiers, Pos2, RawInput};

fn button(pos: Pos2, pressed: bool, modifiers: Modifiers) -> Event {
    Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers,
    }
}
/// A click with these keys held.
fn click(w: &mut Window, at: Pos2, held: Modifiers) {
    w.run(vec![Event::PointerMoved(at)], held);
    w.run(vec![button(at, true, held)], held);
    w.run(vec![button(at, false, held)], held);
}
fn select(w: &mut Window, range: std::ops::Range<u64>) {
    w.studio.span = Some(tools::Span::over(0..=0, &range));
    w.studio.cursor = range.start;
}
#[test]
fn alt_clicks_beside_the_selection_set_both_and_within_disable_them() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.tool = tools::Tool::Select;
    select(&mut w, 19_200..28_800);
    let place = |w: &Window, second| w.at(second, 0, 0.7);
    let near = |a: u64, b: u64| a.abs_diff(b) < 60;
    let at = place(&w, 0.2);
    click(&mut w, at, Modifiers::ALT);
    let rolls = &w.studio.rolls;
    assert!(near(rolls.amounts[0], 9600) && rolls.on == [true, false]);
    let at = place(&w, 0.7);
    click(&mut w, at, Modifiers::ALT);
    let rolls = &w.studio.rolls;
    assert!(near(rolls.amounts[1], 4800) && rolls.on == [true; 2]);
    // The selection and the cursor stay where they are.
    assert_eq!(w.studio.rolled(), 19_200..28_800);
    assert_eq!(w.studio.cursor, 19_200);
    let at = place(&w, 0.42);
    click(&mut w, at, Modifiers::ALT);
    assert_eq!(w.studio.rolls.on, [false, true]);
    let at = place(&w, 0.58);
    click(&mut w, at, Modifiers::ALT);
    assert_eq!(w.studio.rolls.on, [false; 2]);
    assert_eq!(w.studio.rolls.amounts, [0; 2]);
    // The key counts as it was at the click, even if it is up again by now.
    let at = place(&w, 0.7);
    let quick = [true, false].map(|down| button(at, down, Modifiers::ALT));
    w.run(vec![Event::PointerMoved(at)], Modifiers::NONE);
    w.run(quick.to_vec(), Modifiers::NONE);
    assert!(near(w.studio.rolls.amounts[1], 4800) && w.studio.rolls.on == [false, true]);
    assert_eq!(w.studio.rolled(), 19_200..28_800);
    // Without the key it only moves the cursor.
    let at = place(&w, 0.2);
    click(&mut w, at, Modifiers::NONE);
    assert!(near(w.studio.cursor, 9600) && w.studio.span.is_none());
    Ok(())
}
#[test]
fn a_key_switches_both_and_another_sets_them_from_the_cursor() -> Result<()> {
    let mut w = Window::new()?;
    select(&mut w, 19_200..28_800);
    let mut w = Bar {
        ctx: egui::Context::default(),
        studio: std::mem::take(&mut w.studio),
    };
    w.studio.rolls.amounts = [100, 200];
    // Held, it counts once.
    let up = Event::Key {
        key: Key::K,
        physical_key: None,
        pressed: false,
        repeat: false,
        modifiers: Modifiers::COMMAND,
    };
    for (before, after) in [([false; 2], [true; 2]), ([true; 2], [false; 2])] {
        w.studio.rolls.on = before;
        w.chord(Modifiers::COMMAND, Key::K);
        assert_eq!(w.studio.rolls.on, after);
        w.frame(vec![up.clone()]);
    }
    // One alone is joined by the other, and the amounts stay.
    w.studio.rolls.on = [false, true];
    w.chord(Modifiers::COMMAND, Key::K);
    assert_eq!(
        (w.studio.rolls.on, w.studio.rolls.amounts),
        ([true; 2], [100, 200])
    );
    w.studio.rolls.on = [false; 2];
    // Only a Mac tells of its other key.
    w.studio.cursor = 10_000;
    w.studio.point_rolls();
    assert_eq!(
        (w.studio.rolls.on, w.studio.rolls.amounts),
        ([true, false], [9200, 200])
    );
    w.studio.cursor = 20_000;
    w.studio.point_rolls();
    assert_eq!(
        (w.studio.rolls.on, w.studio.rolls.amounts),
        ([true, false], [9200, 200])
    );
    assert!(w.studio.status.starts_with("The cursor"));
    Ok(())
}
#[test]
fn flags_are_dragged_in_the_ruler_alone_or_together() -> Result<()> {
    let mut w = Window::new()?;
    let mut song = Window::new()?;
    song.studio.rework("", |doc, _, _| {
        doc.minimum_frames = Some(192000);
        Ok(Default::default())
    })?;
    let before = song.studio.doc.clone().unwrap();
    let from = pos2(song.at(0., 0, 0.).x + 3., tracks::RULER * 2. + 5.);
    let to = pos2(song.at(0.56, 0, 0.).x, from.y);
    let keys = start::START | Modifiers::SHIFT;
    select(&mut song, 2000..8000);
    song.run(vec![Event::PointerMoved(from)], keys);
    song.run(vec![button(from, true, keys)], keys);
    song.run(vec![Event::PointerMoved(to)], keys);
    song.run(
        vec![Event::Key {
            key: Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: keys,
        }],
        keys,
    );
    song.run(vec![button(to, false, keys)], keys);
    assert_eq!(song.studio.doc.as_ref(), Some(&before));
    assert_eq!(song.studio.time_range(), Some(2000..8000));
    song.run(vec![Event::PointerMoved(from)], keys);
    song.run(vec![button(from, true, keys)], keys);
    song.run(vec![Event::PointerMoved(to)], keys);
    song.run(vec![button(to, false, keys)], keys);
    let moved = song.studio.doc.as_ref().unwrap();
    assert_eq!(
        moved.song.as_ref().map(|s| s.start),
        Some(96000),
        "{}",
        song.studio.status
    );
    assert_eq!(moved.tracks, before.tracks);
    assert_eq!(song.studio.time_range(), Some(2000..8000));
    song.studio.run(Action::Undo(false))?;
    assert_eq!(song.studio.doc, Some(before));
    select(&mut w, 19_200..28_800);
    w.studio.rolls.amounts = [4800, 9600];
    let ruler = |w: &Window, second: f32| pos2(w.at(second, 0, 0.).x, 5.);
    let mut pull = |from: Pos2, to: Pos2, held: Modifiers| {
        let tracks = w.studio.span.as_ref().map(tools::Span::tracks);
        w.run(vec![Event::PointerMoved(from)], held);
        w.run(vec![button(from, true, held)], held);
        w.run(vec![Event::PointerMoved(from.lerp(to, 0.5))], held);
        w.run(vec![Event::PointerMoved(to)], held);
        w.run(vec![button(to, false, held)], held);
        w.run(vec![], Modifiers::NONE);
        if held.alt {
            assert_eq!(w.studio.span.as_ref().map(tools::Span::tracks), tracks);
        }
        (w.studio.rolls.amounts, w.studio.rolled(), w.studio.cursor)
    };
    let near = |a: [u64; 2], b: [u64; 2]| a[0].abs_diff(b[0]) < 60 && a[1].abs_diff(b[1]) < 60;
    let other = Window::new()?;
    let (pre, post) = (vec2(-3., 0.), vec2(3., 0.));
    let to = ruler(&other, 0.1);
    let (amounts, range, cursor) = pull(ruler(&other, 0.3) + pre, to, Modifiers::NONE);
    assert!(near(amounts, [14_400, 9600]), "{amounts:?}");
    assert_eq!((range, cursor), (19_200..28_800, 19_200));
    let to = ruler(&other, 0.7);
    let (amounts, ..) = pull(ruler(&other, 0.8) + post, to, Modifiers::ALT);
    assert!(near(amounts, [4800; 2]), "{amounts:?}");
    // Onto the selection it is nothing, and no further.
    let to = ruler(&other, 0.5);
    let (amounts, range, _) = pull(ruler(&other, 0.3) + pre, to, Modifiers::NONE);
    assert!(near(amounts, [0, 4800]), "{amounts:?}");
    assert_eq!(range, 19_200..28_800);
    // Beside them the ruler selects as before.
    let to = ruler(&other, 0.2);
    let (_, range, _) = pull(ruler(&other, 0.1), to, Modifiers::NONE);
    assert!(range.start.abs_diff(4800) < 60 && range.end.abs_diff(9600) < 60);
    let length = range.end - range.start;
    let (_, slide, cursor) = pull(ruler(&other, 0.2), ruler(&other, 0.5), Modifiers::ALT);
    assert_eq!((slide.end - slide.start, cursor), (length, slide.start));
    assert!(slide.start.abs_diff(19200) < 100, "{slide:?}");
    let (_, resized, cursor) = pull(ruler(&other, 0.4), ruler(&other, 0.3), Modifiers::NONE);
    assert_eq!((resized.end, cursor), (slide.end, resized.start));
    assert!(resized.start.abs_diff(14400) < 60);
    assert_eq!(w.studio.time_range(), Some(resized));
    Ok(())
}
#[test]
fn escape_puts_a_dragged_flag_back() -> Result<()> {
    let mut w = Window::new()?;
    select(&mut w, 19_200..28_800);
    w.studio.rolls.amounts = [4800, 9600];
    let ruler = |w: &Window, second: f32| pos2(w.at(second, 0, 0.).x, 5.);
    let (from, to) = (ruler(&w, 0.3) + vec2(-3., 0.), ruler(&w, 0.1));
    let held = Modifiers::ALT;
    w.run(vec![Event::PointerMoved(from)], held);
    w.run(vec![button(from, true, held)], held);
    w.run(vec![Event::PointerMoved(from.lerp(to, 0.5))], held);
    w.run(vec![Event::PointerMoved(to)], held);
    assert_ne!(w.studio.rolls.amounts, [4800, 9600]);
    let escape = Event::Key {
        key: Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    w.run(vec![escape], Modifiers::NONE);
    w.run(
        vec![Event::PointerMoved(from.lerp(to, 0.7))],
        Modifiers::NONE,
    );
    w.run(vec![button(to, false, Modifiers::NONE)], Modifiers::NONE);
    w.run(vec![], Modifiers::NONE);
    assert_eq!(w.studio.rolls.amounts, [4800, 9600]);
    Ok(())
}
/// The transport by itself, then the keys of the window.
struct Bar {
    ctx: egui::Context,
    studio: Studio,
}
impl Bar {
    fn frame(&mut self, events: Vec<Event>) {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(700., 300.))),
            events,
            ..Default::default()
        };
        let studio = &mut self.studio;
        let _ = self.ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                studio.transport(ui, pos2(20., 20.), toolbar::Form::Full);
                studio.midi_controls(ui, pos2(20., 180.), true);
            });
            studio.shortcuts(ctx);
        });
    }
    fn press(&mut self, name: &str) {
        let named = |ctx: &egui::Context, on| {
            ctx.all_styles_mut(|s| s.debug.show_interactive_widgets = on);
        };
        named(&self.ctx, true);
        self.frame(vec![]);
        self.frame(vec![]);
        named(&self.ctx, false);
        let at = self.ctx.viewport(|v| {
            let all = &v.prev_pass.widgets;
            let mut rects = all.layers().flat_map(|(_, rects)| rects);
            let own = rects.find(|r| {
                let info = all.info(r.id);
                info.is_some_and(|i| i.label.as_deref() == Some(name))
            });
            own.unwrap_or_else(|| panic!("no {name}")).rect.center()
        });
        self.frame(vec![Event::PointerMoved(at)]);
        self.frame(vec![button(at, true, Modifiers::NONE)]);
        self.frame(vec![button(at, false, Modifiers::NONE)]);
        self.frame(vec![]);
    }
    fn write(&mut self, text: &str) {
        self.frame(vec![Event::Text(text.into())]);
    }
    fn key(&mut self, key: Key) {
        self.chord(Modifiers::NONE, key);
    }
    fn chord(&mut self, modifiers: Modifiers, key: Key) {
        self.frame(vec![Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }]);
        self.frame(vec![]);
    }
}
#[test]
fn amounts_are_typed_in_the_transport() -> Result<()> {
    let mut w = Window::new()?;
    select(&mut w, 24_000..36_000);
    let mut bar = Bar {
        ctx: egui::Context::default(),
        studio: std::mem::take(&mut w.studio),
    };
    bar.press("Pre-roll");
    assert_eq!(bar.studio.rolls.on, [true, false]);
    // Without a tempo map a beat takes half a second. The slash goes on.
    bar.press("Pre-roll amount");
    bar.write("0|2");
    bar.write("/");
    assert_eq!(bar.studio.rolls.amounts, [48_000, 0]);
    bar.write("1");
    bar.key(Key::Enter);
    assert_eq!(bar.studio.rolls.amounts, [48_000, 96_000]);
    assert!(bar.studio.rolls.typed.is_none());
    // The key did nothing else.
    assert_eq!(bar.studio.cursor, 24_000);
    bar.press("Post-roll amount");
    bar.write("7");
    bar.key(Key::Escape);
    bar.press("Post-roll amount");
    bar.write("soon");
    bar.key(Key::Enter);
    assert_eq!(bar.studio.rolls.amounts, [48_000, 96_000]);
    assert_eq!(bar.studio.status, "Error · soon is no length");
    bar.press("Pre-roll");
    assert_eq!(bar.studio.rolls.on, [false; 2]);
    Ok(())
}
/// The beats of the first bar, and of all others, last this long.
fn paced(studio: &mut Studio, [first, then]: [u32; 2]) -> Result<()> {
    let tempo = |tick, micros: u32| brotools_engine::midi::Event {
        tick,
        status: 255,
        meta: Some(0x51),
        data: micros.to_be_bytes()[1..].to_vec(),
        was: None,
    };
    let doc = studio.doc.as_mut().unwrap();
    doc.song = Some(std::sync::Arc::new(brotools_engine::Song {
        ppq: 480,
        start: 0,
        events: vec![tempo(0, first), tempo(1920, then)],
        spread: vec![],
        was: vec![],
    }));
    studio.score = brotools_engine::midi::Score::compile(doc)?;
    Ok(())
}
#[test]
fn a_pre_roll_is_counted_up_to_the_selection() -> Result<()> {
    let mut w = Window::new()?;
    paced(&mut w.studio, [500_000, 1_000_000])?;
    select(&mut w, 96_000..144_000);
    let mut bar = Bar {
        ctx: egui::Context::default(),
        studio: std::mem::take(&mut w.studio),
    };
    for (first, second, wanted) in [
        ("Pre-roll amount", "Post-roll amount", [96_000, 192_000]),
        ("Post-roll amount", "Pre-roll amount", [96_000, 192_000]),
    ] {
        bar.studio.rolls.amounts = [0; 2];
        bar.press(first);
        bar.write("1");
        bar.write("/");
        bar.write("1");
        bar.key(Key::Enter);
        assert_eq!(bar.studio.rolls.amounts, wanted, "{first} {second}");
    }
    let bars = Bars::new(bar.studio.doc.as_ref().unwrap(), &bar.studio.score);
    assert_eq!(written(Units::Bars, 0, 96_000, 96_000, &bars), "1|0|000");
    assert_eq!(written(Units::Bars, 1, 96_000, 192_000, &bars), "1|0|000");
    // A session that starts too late for it does not refuse it.
    assert_eq!(read(Units::Bars, 0, 24_000, "1", &bars), Some(120_000));
    assert_eq!(written(Units::Bars, 0, 24_000, 120_000, &bars), "1|0|000");
    // It does not fit there either, though on from here it is shorter.
    paced(&mut bar.studio, [1_000_000, 500_000])?;
    let bars = Bars::new(bar.studio.doc.as_ref().unwrap(), &bar.studio.score);
    assert_eq!(read(Units::Bars, 0, 191_000, "1", &bars), Some(191_000));
    Ok(())
}
#[test]
fn an_untouched_amount_is_not_rounded() -> Result<()> {
    let mut w = Window::new()?;
    select(&mut w, 24_000..36_000);
    let mut bar = Bar {
        ctx: egui::Context::default(),
        studio: std::mem::take(&mut w.studio),
    };
    bar.studio.units = Units::Minutes;
    bar.studio.rolls.amounts = [1000, 20];
    bar.press("Pre-roll amount");
    bar.write("/");
    assert!(bar.studio.rolls.typed.as_ref().is_some_and(|t| t.n == 1));
    bar.key(Key::Enter);
    assert!(bar.studio.rolls.typed.is_none());
    assert_eq!(bar.studio.rolls.amounts, [1000, 20]);
    // A click beside it ends typing as well.
    bar.press("Post-roll amount");
    let at = pos2(600., 280.);
    bar.frame(vec![Event::PointerMoved(at)]);
    bar.frame(vec![button(at, true, Modifiers::NONE)]);
    bar.frame(vec![button(at, false, Modifiers::NONE)]);
    bar.frame(vec![]);
    assert!(bar.studio.rolls.typed.is_none());
    assert_eq!(bar.studio.rolls.amounts, [1000, 20]);
    assert!(!bar.studio.status.starts_with("Error"));
    // What was typed is read in the units it was typed in.
    bar.press("Pre-roll amount");
    bar.write("0.5");
    bar.studio.units = Units::Samples;
    bar.key(Key::Enter);
    assert_eq!(bar.studio.rolls.amounts, [24_000, 20]);
    Ok(())
}
#[test]
fn a_slash_in_an_amount_does_not_nudge() -> Result<()> {
    let mut w = Window::new()?;
    select(&mut w, 24_000..36_000);
    let mut bar = Bar {
        ctx: egui::Context::default(),
        studio: std::mem::take(&mut w.studio),
    };
    bar.studio.board.focus = focus::Focus::Commands;
    let slash = |bar: &mut Bar| {
        let key = Event::Key {
            key: Key::Slash,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        bar.frame(vec![key, Event::Text("/".into())]);
        bar.frame(vec![]);
        bar.studio.rolled()
    };
    bar.press("Pre-roll amount");
    assert_eq!(slash(&mut bar), 24_000..36_000);
    assert_eq!(slash(&mut bar), 24_000..36_000);
    bar.key(Key::Enter);
    assert!(slash(&mut bar).start > 24_000);
    Ok(())
}
#[test]
fn a_pre_roll_reaches_ahead_of_the_first_bar() -> Result<()> {
    let mut w = Window::new()?;
    paced(&mut w.studio, [500_000; 2])?;
    let doc = w.studio.doc.as_mut().unwrap();
    Arc::make_mut(doc.song.as_mut().unwrap()).start = 144_000;
    w.studio.score = brotools_engine::midi::Score::compile(doc)?;
    let bars = Bars::new(doc, &w.studio.score);
    for (text, wanted, shown) in [
        ("1", 96_000, "1|0|000"),
        ("1|2", 144_000, "1|2|000"),
        ("0|1", 24_000, "0|1|000"),
        // There is no room for these.
        ("2", 192_000, "2|0|000"),
    ] {
        let length = read(Units::Bars, 0, 144_000, text, &bars);
        assert_eq!(length, Some(wanted), "{text}");
        assert_eq!(written(Units::Bars, 0, 144_000, wanted, &bars), shown);
    }
    // Into the first bar from ahead of it.
    assert_eq!(read(Units::Bars, 1, 96_000, "1", &bars), Some(96_000));
    assert_eq!(bars.length(96_000, 192_000), "1|0|000");
    Ok(())
}
#[test]
fn bars_read_back_between_ticks_and_across_tempos() -> Result<()> {
    let mut w = Window::new()?;
    for pace in [[500_000; 2], [500_000, 1_000_000], [1_000_000, 500_000]] {
        paced(&mut w.studio, pace)?;
        for start in [0, 7, 50_000, 144_000] {
            let doc = w.studio.doc.as_mut().unwrap();
            Arc::make_mut(doc.song.as_mut().unwrap()).start = start;
            w.studio.score = brotools_engine::midi::Score::compile(doc)?;
            let bars = Bars::new(doc, &w.studio.score);
            for at in [96_000, 96_013, 96_025, 144_000, 200_001] {
                for text in ["0|0|002", "0|1|000", "0|3|100", "1|0|000"] {
                    for n in [0, 1] {
                        let Some(length) = read(Units::Bars, n, at, text, &bars) else {
                            panic!("{text}");
                        };
                        // At its lower limit it takes what there is.
                        if n == 0 && length == at {
                            continue;
                        }
                        let shown = written(Units::Bars, n, at, length, &bars);
                        assert_eq!(shown, text, "{pace:?} {start} {at} {n} {length}");
                    }
                }
            }
        }
    }
    Ok(())
}
#[test]
fn fast_typing_goes_to_the_amount_it_is_meant_for() -> Result<()> {
    let mut w = Window::new()?;
    select(&mut w, 24_000..36_000);
    let mut bar = Bar {
        ctx: egui::Context::default(),
        studio: std::mem::take(&mut w.studio),
    };
    bar.studio.units = Units::Samples;
    let key = |key| Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    let text = |t: &str| Event::Text(t.into());
    for (first, wanted) in [("Pre-roll amount", [1, 2]), ("Post-roll amount", [2, 1])] {
        bar.studio.rolls.amounts = [50, 60];
        bar.press(first);
        // All of it in one frame.
        bar.frame(vec![text("1"), text("/"), text("2"), key(Key::Enter)]);
        bar.frame(vec![]);
        bar.frame(vec![]);
        assert_eq!(bar.studio.rolls.amounts, wanted, "{first}");
        assert!(bar.studio.rolls.typed.is_none());
    }
    bar.press("Pre-roll amount");
    bar.frame(["7", "/", "8", "/", "9"].map(text).to_vec());
    bar.frame(vec![]);
    bar.frame(vec![]);
    bar.key(Key::Enter);
    assert_eq!(bar.studio.rolls.amounts, [9, 8]);
    // The clipboard belongs to the amount behind the slash as well.
    for (first, wanted) in [("Pre-roll amount", [9, 2]), ("Post-roll amount", [2, 8])] {
        bar.studio.rolls.amounts = [9, 8];
        bar.press(first);
        bar.frame(vec![text("/"), Event::Cut, text("2"), key(Key::Enter)]);
        bar.frame(vec![]);
        bar.frame(vec![]);
        assert_eq!(bar.studio.rolls.amounts, wanted, "{first}");
        assert!(!bar.studio.status.starts_with("Error"));
    }
    bar.studio.rolls.amounts = [9, 8];
    // The keys of the last digits are no commands.
    bar.studio.board.focus = focus::Focus::Commands;
    let zoom = bar.studio.zoom;
    bar.press("Pre-roll amount");
    bar.frame(vec![key(Key::T), text("5"), key(Key::Enter)]);
    bar.frame(vec![]);
    assert_eq!((bar.studio.rolls.amounts[0], bar.studio.zoom), (5, zoom));
    bar.frame(vec![key(Key::T)]);
    assert!(bar.studio.zoom != zoom);
    Ok(())
}
#[test]
fn an_empty_selection_does_not_hold_them_where_it_was() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.tool = tools::Tool::Select;
    select(&mut w, 19_200..19_200);
    // During playback the cursor runs on without it.
    w.studio.cursor = 38_400;
    assert_eq!(w.studio.rolled(), 38_400..38_400);
    let at = w.at(0.7, 0, 0.7);
    click(&mut w, at, Modifiers::ALT);
    let rolls = &w.studio.rolls;
    assert!(rolls.amounts[0].abs_diff(4800) < 60, "{:?}", rolls.amounts);
    assert_eq!((rolls.amounts[1], rolls.on), (0, [true, false]));
    w.studio.point_rolls();
    assert!(w.studio.status.starts_with("The cursor"));
    Ok(())
}
#[test]
fn a_click_within_takes_the_nearer_one() {
    for (at, n) in [(100, 0), (102, 0), (103, 1), (105, 1)] {
        let mut rolls = Rolls {
            amounts: [7; 2],
            on: [true; 2],
            typed: None,
        };
        rolls.point(&(100..105), at);
        assert_eq!((rolls.amounts[n], rolls.on[n]), (0, false), "{at}");
        assert_eq!((rolls.amounts[1 - n], rolls.on[1 - n]), (7, true), "{at}");
    }
}
#[test]
fn a_flag_at_the_edge_of_the_view_can_be_dragged_back() -> Result<()> {
    let mut w = Window::new()?;
    select(&mut w, 19_200..28_800);
    // The first reaches beyond the start of the session.
    w.studio.rolls.amounts = [96_000, 19_200];
    let end = w.studio.end;
    assert_eq!(end, 48_000);
    for (from, side, to) in [(0., 3., 0.2), (1., -3., 0.8)] {
        let from = pos2(w.at(from, 0, 0.).x + side, 5.);
        let to = pos2(w.at(to, 0, 0.).x, 5.);
        let none = Modifiers::NONE;
        w.run(vec![Event::PointerMoved(from)], none);
        w.run(vec![button(from, true, none)], none);
        w.run(vec![Event::PointerMoved(from.lerp(to, 0.5))], none);
        w.run(vec![Event::PointerMoved(to)], none);
        w.run(vec![button(to, false, none)], none);
        w.run(vec![], none);
    }
    let [before, after] = w.studio.rolls.amounts;
    assert!(before.abs_diff(9600) < 60 && after.abs_diff(9600) < 60);
    assert_eq!(w.studio.rolled(), 19_200..28_800);
    Ok(())
}
#[test]
fn a_length_reads_back_as_it_is_shown() {
    let mut doc = blank();
    let score = Default::default();
    for (rate, _) in brotools_engine::timecode::Rate::ALL {
        doc.timecode.rate = rate;
        let bars = Bars::new(&doc, &score);
        for from in [0, 1001, 2_880_000] {
            for (units, name) in Units::ALL {
                for length in [0, 1, 777, 48_000, 1_234_567] {
                    for n in [0, 1] {
                        let shown = written(units, n, from, length, &bars);
                        let read = read(units, n, from, &shown, &bars).unwrap();
                        assert!(read.abs_diff(length) < 2100, "{name} {shown}: {read}");
                        let again = written(units, n, from, read, &bars);
                        assert_eq!(again, shown, "{name} {n} {from} {length}");
                    }
                }
            }
        }
    }
    let bars = Bars::new(&doc, &score);
    for (units, text, wanted) in [
        (Units::Samples, " 512 ", Some(512)),
        (Units::Minutes, "2.5", Some(120_000)),
        (Units::Minutes, "1:00.25", Some(2_892_000)),
        (Units::Bars, "2", Some(192_000)),
        // No more than a day.
        (Units::Samples, "99999999999999", Some(4_147_200_000)),
        (Units::Minutes, "inf", None),
        (Units::Minutes, "-1", None),
        (Units::Bars, "1|x", None),
        (Units::Bars, "1|1|1|1", None),
        (Units::Samples, "", None),
    ] {
        for n in [0, 1] {
            assert_eq!(read(units, n, 0, text, &bars), wanted, "{text}");
        }
    }
}
#[test]
fn wait_for_note_has_a_button_and_a_key() -> Result<()> {
    let mut w = Window::new()?;
    let mut bar = Bar {
        ctx: egui::Context::default(),
        studio: std::mem::take(&mut w.studio),
    };
    bar.studio.count.on = true;
    bar.press("Wait for Note");
    assert!(bar.studio.tape.wait.on && !bar.studio.count.on);
    bar.key(Key::F11);
    assert!(!bar.studio.tape.wait.on);
    // Held, it counts once.
    bar.key(Key::F11);
    assert!(!bar.studio.tape.wait.on);
    bar.frame(vec![Event::Key {
        key: Key::F11,
        physical_key: None,
        pressed: false,
        repeat: false,
        modifiers: Modifiers::NONE,
    }]);
    bar.key(Key::F11);
    assert!(bar.studio.tape.wait.on);
    // Long enough for the clicks before not to count as well.
    (0..60).for_each(|_| bar.frame(vec![]));
    bar.press("Count Off");
    assert!(!bar.studio.tape.wait.on && bar.studio.count.on);
    // The second click opens the options and takes the first one back.
    bar.press("Count Off");
    assert!(bar.studio.tape.wait.on && !bar.studio.count.on);
    Ok(())
}
