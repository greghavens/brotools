//! The controls of the count-off, and how long it takes.
use super::*;
use brotools_engine::midi::Score;
use egui::{Event, Modifiers, Pos2, RawInput};

#[test]
fn bars_last_as_long_as_the_meter_and_the_tempo_say() {
    let mut doc = blank();
    doc.sample_rate = 48_000;
    let score = Score::default();
    let bars = Bars::new(&doc, &score);
    let mut count = Count::default();
    assert_eq!(count.beats(0, true, &bars), (0, 0));
    count.on = true;
    // Two bars of four beats, half a second each.
    assert_eq!(count.beats(0, false, &bars), (8, 192_000));
    count.recording = true;
    assert_eq!(count.beats(0, false, &bars), (0, 0));
    assert_eq!(count.beats(0, true, &bars), (8, 192_000));
}
fn frame(ctx: &egui::Context, studio: &mut Studio, events: Vec<Event>, time: f64) {
    let input = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(700., 400.))),
        events,
        time: Some(time),
        ..Default::default()
    };
    let _ = ctx.run(input, |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            let shown = studio.count_shown();
            let place = Rect::from_min_size(pos2(20., 20.), vec2(137., 11.));
            studio.count_field(ui, place, &shown);
        });
        studio.dialog_window(ctx);
    });
}
#[test]
fn a_click_turns_it_over_and_two_open_its_options() {
    let ctx = egui::Context::default();
    let mut studio = Studio::default();
    let at = pos2(60., 25.);
    let press = |pressed| Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    let click = |studio: &mut Studio, time: f64| {
        frame(&ctx, studio, vec![Event::PointerMoved(at)], time);
        frame(&ctx, studio, vec![press(true)], time + 0.01);
        frame(&ctx, studio, vec![press(false)], time + 0.02);
    };
    frame(&egui::Context::default(), &mut studio, vec![], 0.);
    click(&mut studio, 1.);
    assert!(studio.count.on && studio.dialog.is_none());
    click(&mut studio, 3.);
    assert!(!studio.count.on);
    click(&mut studio, 5.);
    click(&mut studio, 5.1);
    // Both clicks together leave it as it was.
    assert!(!studio.count.on);
    let Some(dialogs::Dialog::Count(count, click)) = &mut studio.dialog else {
        panic!("no dialog");
    };
    (count.bars, count.recording) = (3, true);
    click.when = click::When::CountOff;
    let enter = Event::Key {
        key: egui::Key::Enter,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    frame(&ctx, &mut studio, vec![enter], 7.);
    assert!(studio.dialog.is_none());
    assert_eq!((studio.count.bars, studio.count.recording), (3, true));
    assert!(studio.click.on && studio.click.when == click::When::CountOff);
}
