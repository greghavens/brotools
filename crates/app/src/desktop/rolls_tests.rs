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
    for (before, after) in [([false; 2], [true; 2]), ([true; 2], [false; 2])] {
        w.studio.rolls.on = before;
        w.chord(Modifiers::COMMAND, Key::K);
        assert_eq!(w.studio.rolls.on, after);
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
    select(&mut w, 19_200..28_800);
    w.studio.rolls.amounts = [4800, 9600];
    let ruler = |w: &Window, second: f32| pos2(w.at(second, 0, 0.).x, 5.);
    let mut pull = |from: Pos2, to: Pos2, held: Modifiers| {
        w.run(vec![Event::PointerMoved(from)], held);
        w.run(vec![button(from, true, held)], held);
        w.run(vec![Event::PointerMoved(from.lerp(to, 0.5))], held);
        w.run(vec![Event::PointerMoved(to)], held);
        w.run(vec![button(to, false, held)], held);
        w.run(vec![], Modifiers::NONE);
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
                    let shown = rulers::show_length(units, from, from + length, &bars);
                    let read = read_length(units, &shown, from, &bars).unwrap();
                    assert!(read.abs_diff(length) < 2100, "{name} {shown}: {read}");
                    let again = rulers::show_length(units, from, from + read, &bars);
                    assert_eq!(again, shown, "{name} {from} {length}");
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
        assert_eq!(read_length(units, text, 0, &bars), wanted, "{text}");
    }
}
