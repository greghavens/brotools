use super::*;
use brotools_engine::Location;
use hear::tests::Room;

/// A key as `start` hands it on: what it means, and where it is.
fn event(key: Key, place: Key, repeat: bool) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: Some(place),
        pressed: true,
        repeat,
        modifiers: Default::default(),
    }
}
/// A key of the keypad with Num Lock on, or of a Mac.
pub(in crate::desktop) fn key(name: char) -> egui::Event {
    let (key, place) = match name {
        '.' => (Key::Period, Key::F30),
        'E' => (Key::Enter, Key::F31),
        n => {
            let n = n.to_digit(10).unwrap() as usize;
            (DIGITS[n], PADS[n].0)
        }
    };
    event(key, place, false)
}
/// A frame of the whole window.
pub(in crate::desktop) fn frame(
    ctx: &egui::Context,
    studio: &mut Studio,
    time: f64,
    events: Vec<egui::Event>,
) {
    // Each goes up again at once, as egui tells itself what repeats.
    let events = events.into_iter().flat_map(|down| {
        let mut up = down.clone();
        if let egui::Event::Key { pressed, .. } = &mut up {
            *pressed = false;
        }
        [down, up]
    });
    let input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(1480., 860.))),
        time: Some(time),
        events: events.collect(),
        ..Default::default()
    };
    let mut own = eframe::Frame::_new_kittest();
    let _ = ctx.run(input, |ctx| eframe::App::update(studio, ctx, &mut own));
}
struct Desk {
    room: Room,
    ctx: egui::Context,
    time: f64,
}
impl Desk {
    /// Without any other window. The cursor is at a quarter of a second.
    fn new() -> Result<Self> {
        let mut room = Room::new()?;
        room.studio.cursor = 12_000;
        room.studio.click.on = false;
        room.studio.units = rulers::Units::Samples;
        let ctx = egui::Context::default();
        prepare(&ctx);
        let mut desk = Self {
            room,
            ctx,
            time: 1.,
        };
        desk.frame(vec![]);
        Ok(desk)
    }
    fn frame(&mut self, events: Vec<egui::Event>) {
        self.time += 0.1;
        frame(&self.ctx, &mut self.room.studio, self.time, events);
    }
    /// One after the other, each in a frame of its own.
    fn press(&mut self, names: &str) {
        for name in names.chars() {
            self.frame(vec![key(name)]);
        }
    }
    fn plays(&self) -> bool {
        self.room.studio.playback.is_some() && !self.room.studio.paused
    }
    fn locate(&mut self) {
        let all = [(1, 4_000, None), (12, 20_000, Some(30_000))];
        let all = all.map(|(number, start, end)| Location {
            number,
            name: format!("Place {number}"),
            start,
            end,
            comments: String::new(),
        });
        self.room.studio.doc.as_mut().unwrap().locations = all.into();
    }
    fn locations(&self) -> usize {
        self.room.studio.doc.as_ref().unwrap().locations.len()
    }
}

#[test]
fn every_key_of_transport_mode_does_what_it_says() -> Result<()> {
    let mut desk = Desk::new()?;
    desk.press("0");
    assert!(desk.plays());
    desk.press("0");
    assert!(!desk.plays() && desk.room.studio.cursor == 12_000);
    let steps = [false, true].map(|on| desk.room.studio.nudged(12_000, on));
    let end = desk.room.studio.end;
    for (name, to) in ['1', '2'].into_iter().zip(steps) {
        desk.room.studio.cursor = 12_000;
        desk.press(&name.to_string());
        assert_eq!(desk.room.studio.cursor, to.min(end), "{name}");
    }
    desk.press("3");
    assert_eq!(
        desk.room.studio.status,
        "Error · record-enable a track first"
    );
    desk.room.studio.span = Some(tools::Span::over(0..=0, &(1_000..9_000)));
    for on in [true, false] {
        desk.press("4");
        assert_eq!(desk.room.studio.cycle.enabled, on);
    }
    for (name, mode) in [
        ("5", live::Mode::Loop),
        ("6", live::Mode::Quick),
        ("6", live::Mode::Normal),
        ("5", live::Mode::Loop),
        ("5", live::Mode::Normal),
    ] {
        desk.press(name);
        assert!(desk.room.studio.tape.mode == mode, "{name}");
    }
    let state = |s: &Studio| [s.click.on, s.count.on, s.inputs.take.merge];
    let mut wanted = state(&desk.room.studio);
    for (n, name) in ["7", "8", "9"].into_iter().enumerate() {
        for _ in 0..2 {
            desk.press(name);
            wanted[n] ^= true;
            assert_eq!(state(&desk.room.studio), wanted, "{name}");
        }
    }
    // The button is off in Loop Record.
    desk.press("59");
    assert_eq!(state(&desk.room.studio), wanted);
    Ok(())
}
#[test]
fn the_number_row_and_num_lock_leave_the_transport_alone() -> Result<()> {
    let mut desk = Desk::new()?;
    let state = |s: &Studio| (s.click.on, s.count.on, s.cursor, s.playback.is_some());
    let before = state(&desk.room.studio);
    for key in DIGITS {
        desk.frame(vec![event(key, key, false)]);
    }
    assert_eq!(state(&desk.room.studio), before);
    assert!(desk.room.studio.tape.mode == live::Mode::Normal);
    // Without Num Lock 7 is Home, 1 is End, and 5 has no name but its place.
    for (key, place) in [
        (Key::Insert, Key::F20),
        (Key::End, Key::F21),
        (Key::F25, Key::F25),
        (Key::Delete, Key::F30),
    ] {
        desk.frame(vec![event(key, place, false)]);
        assert_eq!(state(&desk.room.studio), before, "{key:?}");
        assert!(desk.room.studio.keypad.typed.is_none());
    }
    desk.frame(vec![event(Key::Home, Key::F27, false)]);
    assert_eq!(desk.room.studio.cursor, 0);
    assert_eq!(desk.room.studio.click.on, before.0);
    // Nor with anything held.
    let mut held = key('7');
    if let egui::Event::Key { modifiers, .. } = &mut held {
        *modifiers = egui::Modifiers::ALT;
    }
    desk.frame(vec![held]);
    assert_eq!(desk.room.studio.click.on, before.0);
    Ok(())
}
#[test]
fn a_key_that_is_held_counts_once() -> Result<()> {
    let mut desk = Desk::new()?;
    desk.room.studio.cursor = 40_000;
    let once = desk.room.studio.nudged(40_000, false);
    // egui tells the repeats itself, as the key never goes up.
    for _ in 0..5 {
        let studio = &mut desk.room.studio;
        let input = egui::RawInput {
            events: vec![key('1'), key('7')],
            ..Default::default()
        };
        let mut own = eframe::Frame::_new_kittest();
        let _ = desk
            .ctx
            .run(input, |ctx| eframe::App::update(studio, ctx, &mut own));
    }
    assert_eq!(desk.room.studio.cursor, once);
    assert!(desk.room.studio.click.on);
    Ok(())
}
#[test]
fn a_location_is_recalled_by_its_number() -> Result<()> {
    for mode in [Mode::Transport, Mode::Classic] {
        let mut desk = Desk::new()?;
        desk.locate();
        desk.room.studio.keypad.choices.mode = mode;
        let whole = |n: &str| match mode {
            Mode::Transport => format!(".{n}."),
            Mode::Classic => format!("{n}."),
        };
        desk.press(&whole("1"));
        assert_eq!(desk.room.studio.cursor, 4_000, "{mode:?}");
        desk.press(&whole("12"));
        assert_eq!(desk.room.studio.cursor, 20_000);
        assert_eq!(desk.room.studio.cycle.active(), Some(20_000..30_000));
        // All of it within one frame.
        desk.frame(whole("1").chars().map(key).collect());
        assert_eq!(desk.room.studio.cursor, 4_000);
        desk.press(&whole("7"));
        let told = "There is no memory location 7";
        assert_eq!(desk.room.studio.status, told);
        assert_eq!(desk.room.studio.cursor, 4_000);
        // More digits than any number has.
        desk.press(&whole("999999999999999"));
        assert!(desk.room.studio.status.starts_with("There is no memory"));
        // None of the digits did anything else.
        let studio = &desk.room.studio;
        assert!(!studio.click.on && studio.playback.is_none());
        assert!(studio.tape.mode == live::Mode::Normal);
    }
    Ok(())
}
#[test]
fn a_number_that_is_not_finished_is_forgotten() -> Result<()> {
    let mut desk = Desk::new()?;
    desk.locate();
    desk.press(".1");
    desk.time += REST + 0.1;
    // The keys are those of the transport again.
    desk.press("7");
    assert!(desk.room.studio.click.on);
    desk.press(".1E");
    assert_eq!(desk.locations(), 2);
    desk.press("7");
    assert!(!desk.room.studio.click.on && desk.room.studio.cursor == 12_000);
    // Another point begins anew.
    desk.press("..1.");
    assert_eq!(desk.room.studio.cursor, 4_000);
    Ok(())
}
#[test]
fn classic_mode_only_recalls() -> Result<()> {
    let mut desk = Desk::new()?;
    desk.room.studio.keypad.choices.mode = Mode::Classic;
    // Without effect here, as the window says.
    desk.room.studio.keypad.choices.apart = true;
    let state = |s: &Studio| (s.click.on, s.count.on, s.cursor, s.playback.is_some());
    let before = state(&desk.room.studio);
    for name in "0123456789".chars() {
        desk.time += REST + 0.1;
        desk.press(&name.to_string());
    }
    assert_eq!(state(&desk.room.studio), before);
    desk.time += REST + 0.1;
    desk.press("E");
    assert_eq!(desk.locations(), 1);
    assert!(!desk.plays());
    Ok(())
}
#[test]
fn enter_adds_a_location_or_plays() -> Result<()> {
    let mut desk = Desk::new()?;
    desk.press("E");
    let studio = &desk.room.studio;
    assert_eq!(studio.doc.as_ref().unwrap().locations[0].start, 12_000);
    assert!(!desk.plays() && desk.room.studio.cursor == 12_000);
    desk.room.studio.keypad.choices.apart = true;
    desk.press("E");
    assert!(desk.plays() && desk.locations() == 1);
    // It never stops, and 0 never plays.
    desk.press("E");
    assert!(desk.plays());
    desk.press("0");
    assert!(!desk.plays());
    desk.press("0");
    assert!(!desk.plays());
    desk.room.studio.cursor = 20_000;
    desk.press(".E");
    assert!(!desk.plays() && desk.locations() == 2);
    // Enter of the other block goes to the start, as ever.
    desk.frame(vec![event(Key::Enter, Key::Enter, false)]);
    assert!(desk.room.studio.cursor == 0 && desk.locations() == 2);
    // 0 takes back Record as the Stop button does.
    desk.room.studio.tape.ready = true;
    desk.press("0");
    assert!(!desk.room.studio.tape.ready);
    Ok(())
}
#[test]
fn a_dialog_keeps_its_enter_and_no_recording_begins_behind_it() -> Result<()> {
    let mut desk = Desk::new()?;
    desk.locate();
    let before = desk.room.studio.cursor;
    desk.room.press(2, arm::Press::Record);
    desk.room.studio.open_locations();
    assert!(desk.room.studio.dialog_open());
    desk.frame(vec![]);
    desk.press("3");
    let refused = format!("Error · {}", live::DIALOG);
    assert_eq!(desk.room.studio.status, refused);
    desk.room.studio.status.clear();
    desk.room.studio.tape.ready = true;
    desk.press("0");
    assert_eq!(desk.room.studio.status, refused);
    desk.press("124567890.1.E");
    let studio = &mut desk.room.studio;
    assert!(studio.tape.live.is_none() && studio.playback.is_none());
    assert!(!studio.click.on && studio.cursor == before);
    assert!(studio.tape.mode == live::Mode::Normal);
    studio.locations = None;
    assert_eq!(studio.doc.as_ref().unwrap().locations.len(), 2);
    // Nothing of it was kept for later.
    desk.frame(vec![]);
    assert_eq!(desk.room.studio.cursor, before);
    Ok(())
}
#[test]
fn enter_that_answers_a_question_is_spent() -> Result<()> {
    let mut desk = Desk::new()?;
    desk.room.studio.keypad.asked = true;
    let ctx = desk.ctx.clone();
    for apart in [false, true] {
        desk.room.studio.keypad.choices.apart = apart;
        ctx.data_mut(|d| d.insert_temp(pressed_id(), vec![Pad::Enter]));
        let _ = ctx.run(Default::default(), |ctx| {
            assert!(!desk.room.studio.run_pads(ctx, true));
        });
        assert!(desk.locations() == 0 && !desk.plays());
    }
    Ok(())
}
#[test]
fn a_field_keeps_what_is_typed_and_its_enter() {
    let ctx = egui::Context::default();
    prepare(&ctx);
    let mut typed = String::new();
    let mut pass = |focus: bool, events| {
        let input = egui::RawInput {
            events,
            ..Default::default()
        };
        let mut left = 0;
        let _ = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let field = ui.text_edit_singleline(&mut typed);
                if focus {
                    field.request_focus();
                }
            });
            claim(ctx);
            let all = ctx.data_mut(|d| d.remove_temp::<Vec<Pad>>(pressed_id()));
            left = all.map_or(0, |all| all.len());
        });
        left
    };
    pass(true, vec![]);
    let mut events = vec![];
    for name in ['4', '.', '2'] {
        events.push(key(name));
        events.push(egui::Event::Text(name.into()));
    }
    assert_eq!(pass(false, events), 0);
    // This one leaves the field within the same pass.
    assert_eq!(pass(false, vec![key('E')]), 0);
    assert_eq!(pass(false, vec![key('5')]), 1);
    assert_eq!(typed, "4.2");
}
/// Every window but the main one gets this key.
fn press_in_windows(event: Option<egui::Event>) {
    egui::Context::set_immediate_viewport_renderer(move |ctx, window| {
        let id = window.ids.this;
        let mut input = egui::RawInput {
            viewport_id: id,
            events: event.clone().into_iter().collect(),
            ..Default::default()
        };
        input.viewports.insert(id, Default::default());
        let mut show = Some(window.viewport_ui_cb);
        let _ = ctx.run(input, |ctx| {
            if let Some(mut show) = show.take() {
                show(ctx);
            }
        });
    });
}
#[test]
fn the_keypad_works_in_every_window() -> Result<()> {
    for own in 0..3 {
        let mut desk = Desk::new()?;
        desk.ctx.set_embed_viewports(false);
        let studio = &mut desk.room.studio;
        match own {
            0 => studio.floats.transport = true,
            1 => {
                studio.add_midi(None)?;
                let track = studio.doc.as_ref().unwrap().tracks.len() - 1;
                studio.open_midi_editor(track);
                assert_eq!(studio.editors.open.len(), 1);
            }
            _ => {
                let trim = brotools_engine::plugins::spec("trim");
                studio.open_audiosuite(trim.ok_or("no trim")?);
            }
        }
        press_in_windows(None);
        desk.frame(vec![]);
        let ctx = desk.ctx.clone();
        let one = |desk: &mut Desk, name| {
            press_in_windows(Some(key(name)));
            desk.time += 0.1;
            let input = egui::RawInput {
                time: Some(desk.time),
                ..Default::default()
            };
            let mut frame = eframe::Frame::_new_kittest();
            let studio = &mut desk.room.studio;
            let _ = ctx.run(input, |ctx| eframe::App::update(studio, ctx, &mut frame));
            // It goes up again.
            let mut up = key(name);
            if let egui::Event::Key { pressed, .. } = &mut up {
                *pressed = false;
            }
            press_in_windows(Some(up));
            desk.frame(vec![]);
        };
        one(&mut desk, '7');
        assert!(desk.room.studio.click.on, "{own}");
        one(&mut desk, '0');
        assert!(desk.plays(), "{own}");
        one(&mut desk, '0');
        assert!(!desk.plays(), "{own}");
        one(&mut desk, 'E');
        assert_eq!(desk.locations(), 1, "{own}");
        assert_eq!(desk.room.studio.cursor, 12_000, "{own}");
        press_in_windows(None);
    }
    Ok(())
}
