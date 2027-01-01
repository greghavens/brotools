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
            general: Default::default(),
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
    let mut shuttle = Desk::new()?;
    let studio = &mut shuttle.room.studio;
    studio.keypad.choices.mode = Mode::Shuttle;
    studio.mark(tools::Span::over(0..=0, &(4000..12000)))?;
    let ctx = &shuttle.ctx;
    let mut send = |events: Vec<egui::Event>| {
        shuttle.time += 0.1;
        let input = egui::RawInput {
            events,
            time: Some(shuttle.time),
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| {
            studio.note_pads(ctx);
            claim(ctx);
            claim(ctx);
            studio.run_pads(ctx, true);
        });
        assert_eq!(studio.locked(), None);
        assert_eq!(studio.time_range(), Some(4000..12000));
        studio.scrub.is_some()
    };
    let mut up = key('6');
    if let egui::Event::Key { pressed, .. } = &mut up {
        *pressed = false;
    }
    assert!(send(vec![key('6')]));
    assert!(send(vec![]));
    assert!(send(vec![up.clone(), key('6')]));
    assert!(!send(vec![up]));
    assert!(send(vec![key('0')]));
    assert!(!send(vec![egui::Event::WindowFocused(false)]));
    for (middle, slow) in [(2, 0.0625), (5, 0.5), (8, 2.)] {
        let chord = 1u16 << middle;
        assert_eq!(rate(chord), None);
        assert_eq!(rate(chord | chord << 1), Some((slow, false)));
        assert_eq!(rate(chord | chord >> 1), Some((-slow, false)));
    }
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
    for mode in [Mode::Transport, Mode::Classic, Mode::Shuttle] {
        let mut desk = Desk::new()?;
        desk.locate();
        desk.room.studio.keypad.choices.mode = mode;
        let whole = |n: &str| match mode {
            Mode::Transport | Mode::Shuttle => format!(".{n}."),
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
        // More digits than any number has, and some that begin like one.
        for long in ["999999999999999", "00000000012", "42949672970"] {
            desk.room.studio.cursor = 4_000;
            desk.press(&whole(long));
            let found = long == "00000000012";
            let at = if found { 20_000 } else { 4_000 };
            assert_eq!(desk.room.studio.cursor, at, "{long}");
            let told = desk.room.studio.status.starts_with("There is no memory");
            assert!(found || told, "{long}");
        }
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
    let mut naming = Desk::new()?;
    naming.press("0E");
    assert!(naming.plays() && naming.locations() == 1);
    assert_eq!(
        naming.room.studio.doc.as_ref().unwrap().locations[0].name,
        "Marker 1"
    );
    naming.room.studio.preferences.locations.auto = false;
    naming.press("E");
    assert!(naming.room.studio.memory.dialog.is_some());
    let captured = naming.room.studio.playback.as_ref().unwrap().ctrl.cursor();
    naming.room.step(8);
    assert!(naming.room.studio.playback.as_ref().unwrap().ctrl.cursor() > captured);
    naming.frame(vec![]);
    naming.press("E");
    assert_eq!(naming.locations(), 2);
    assert_eq!(
        naming.room.studio.doc.as_ref().unwrap().locations[1].start,
        captured
    );
    naming.press("0");
    let studio = &mut naming.room.studio;
    studio.preferences.locations.marker = false;
    studio.preferences.locations.auto = true;
    studio.span = Some(tools::Span::over(0..=0, &(1300..5400)));
    studio.new_location();
    studio.memory.dialog.as_mut().unwrap().time = memory::Has::Selection;
    naming.press("E");
    naming.room.studio.span = Some(tools::Span::over(0..=0, &(2600..7400)));
    naming.press("E");
    let saved = &naming.room.studio.doc.as_ref().unwrap().locations;
    assert!(
        saved
            .iter()
            .any(|l| l.name == "2600" && l.start == 2600 && l.end == Some(7400)),
        "{saved:?}"
    );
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
    let held = Held {
        asked: true,
        took: false,
    };
    let ctx = desk.ctx.clone();
    for apart in [false, true] {
        desk.room.studio.keypad.choices.apart = apart;
        ctx.data_mut(|d| d.insert_temp(pressed_id(), vec![(Pad::Enter, held)]));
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
            left = pressed(ctx).len();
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
/// Every window but the main one gets these.
pub(in crate::desktop) fn press_in_windows(events: Vec<egui::Event>) {
    egui::Context::set_immediate_viewport_renderer(move |ctx, window| {
        let id = window.ids.this;
        let mut input = egui::RawInput {
            viewport_id: id,
            events: events.clone(),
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
        press_in_windows(vec![]);
        desk.frame(vec![]);
        let ctx = desk.ctx.clone();
        let one = |desk: &mut Desk, name| {
            press_in_windows(vec![key(name)]);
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
            press_in_windows(vec![up]);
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
        press_in_windows(vec![]);
    }
    Ok(())
}

#[test]
fn no_number_records_behind_a_dialog() -> Result<()> {
    let mut desk = Desk::new()?;
    desk.locate();
    desk.room.press(2, arm::Press::Record);
    desk.room.studio.open_locations();
    let before = desk.room.studio.cursor;
    let refused = format!("Error · {}", live::DIALOG);
    for whole in [".3.", ".0.", ".12."] {
        desk.room.studio.status.clear();
        desk.press(&whole[..2]);
        assert_ne!(desk.room.studio.status, refused, "{whole}");
        desk.press(&whole[2..]);
        assert_eq!(desk.room.studio.status, refused, "{whole}");
        assert_eq!(desk.room.studio.cursor, before);
    }
    Ok(())
}
#[test]
fn a_key_that_comes_with_the_answer_to_a_dialog_records_nothing() -> Result<()> {
    for name in ['3', '0', 'E'] {
        let mut desk = Desk::new()?;
        desk.ctx.set_embed_viewports(false);
        let studio = &mut desk.room.studio;
        let doc = studio.doc.as_mut().unwrap();
        doc.tracks[0]
            .inserts
            .push(brotools_engine::plugins::Insert::new("eq7"));
        studio.arm(2, arm::Press::Record(arm::Reach::One));
        studio.keypad.choices.apart = name == 'E';
        studio.rack.pretend_deletion();
        press_in_windows(vec![]);
        desk.frame(vec![]);
        desk.frame(vec![]);
        assert!(desk.room.studio.rack.asks(), "{name}");
        desk.room.studio.tape.ready = name != '3';
        press_in_windows(vec![event(Key::Escape, Key::Escape, false), key(name)]);
        desk.frame(vec![]);
        press_in_windows(vec![]);
        let studio = &desk.room.studio;
        assert!(!studio.rack.asks(), "{name}");
        assert!(studio.tape.live.is_none() && studio.playback.is_none());
        if name != 'E' {
            assert_eq!(studio.status, format!("Error · {}", live::DIALOG));
        }
    }
    Ok(())
}
/// The dialog is over before the keys are heard.
#[test]
fn a_key_that_comes_as_a_render_ends_records_nothing() -> Result<()> {
    for name in ['3', '0'] {
        let mut desk = Desk::new()?;
        let studio = &mut desk.room.studio;
        studio.arm(2, arm::Press::Record(arm::Reach::One));
        studio.tape.ready = name == '0';
        studio.pretend_render_ends();
        desk.frame(vec![key(name)]);
        let studio = &desk.room.studio;
        assert!(!studio.suites.busy());
        assert!(studio.tape.live.is_none() && studio.playback.is_none());
        assert_eq!(studio.status, format!("Error · {}", live::DIALOG));
    }
    Ok(())
}
/// The same while a button gets the focus, which holds the key back for a pass.
#[test]
fn a_key_that_waits_for_the_focus_still_answers_to_what_has_ended() -> Result<()> {
    for name in ['3', '0'] {
        let mut desk = Desk::new()?;
        desk.frame(vec![]);
        desk.frame(vec![]);
        let studio = &mut desk.room.studio;
        studio.arm(2, arm::Press::Record(arm::Reach::One));
        studio.tape.ready = name == '0';
        studio.pretend_render_ends();
        desk.frame(vec![event(Key::Tab, Key::Tab, false), key(name)]);
        assert!(!desk.room.studio.suites.busy());
        assert_ne!(
            desk.room.studio.status,
            format!("Error · {}", live::DIALOG),
            "it waits"
        );
        desk.frame(vec![]);
        desk.frame(vec![]);
        let studio = &desk.room.studio;
        assert!(studio.tape.live.is_none() && studio.playback.is_none());
        assert_eq!(studio.status, format!("Error · {}", live::DIALOG));
        // Those that come later are heard as ever.
        desk.room.studio.tape.ready = false;
        desk.press("0");
        assert!(desk.plays(), "{name}");
    }
    // It was meant for a take that has landed since.
    let mut desk = Desk::new()?;
    let held = Held {
        asked: false,
        took: true,
    };
    let ctx = desk.ctx.clone();
    for digit in [0, 3] {
        ctx.data_mut(|d| d.insert_temp(pressed_id(), vec![(Pad::Digit(digit), held)]));
        let _ = ctx.run(Default::default(), |ctx| {
            desk.room.studio.run_pads(ctx, true);
        });
        assert!(!desk.plays() && !desk.room.studio.tape.ready, "{digit}");
    }
    Ok(())
}
fn pressed(ctx: &egui::Context) -> Vec<Pad> {
    let all = ctx.data_mut(|d| d.remove_temp::<Vec<(Pad, Held)>>(pressed_id()));
    all.unwrap_or_default().into_iter().map(|p| p.0).collect()
}
/// A number that can be dragged becomes a field with the focus, and a button
/// stays one.
#[test]
fn a_digit_that_comes_with_a_new_focus_goes_where_it_belongs() {
    for field in [false, true] {
        let ctx = egui::Context::default();
        prepare(&ctx);
        let (mut number, mut first) = (5., true);
        let mut pass = |events| {
            let input = egui::RawInput {
                events,
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    match field {
                        true => ui.add(egui::DragValue::new(&mut number)),
                        false => ui.button("Play"),
                    };
                    // The keys go back from here, when that one is drawn already.
                    let next = ui.button("Next");
                    if std::mem::take(&mut first) {
                        next.request_focus();
                    }
                });
                claim(ctx);
            });
            (pressed(&ctx), number)
        };
        let typed = |name: char| [key(name), egui::Event::Text(name.into())];
        let up = |name| {
            let mut up = key(name);
            if let egui::Event::Key { pressed, .. } = &mut up {
                *pressed = false;
            }
            up
        };
        let three = vec![Pad::Digit(3)];
        assert_eq!(pass(vec![]), (vec![], 5.));
        assert_eq!(pass(vec![]), (vec![], 5.));
        let mut both = vec![event(Key::Tab, Key::Tab, false)];
        if let egui::Event::Key { modifiers, .. } = &mut both[0] {
            *modifiers = egui::Modifiers::SHIFT;
        }
        both.extend(typed('3'));
        assert_eq!(pass(both), (vec![], 5.), "nobody knows yet");
        // It goes up, or the next one would count as held.
        let next = pass(vec![up('3')]);
        match field {
            true => assert_eq!(next, (vec![], 53.)),
            false => assert_eq!(next, (three.clone(), 5.)),
        }
        let next = pass(typed('3').to_vec());
        match field {
            // A field that has just got the focus has all of it selected.
            true => assert_eq!(next, (vec![], 3.)),
            false => assert_eq!(next, (three, 5.)),
        }
    }
}
/// Of the main window, or one of its own.
pub(in crate::desktop) fn has_focus(ctx: &egui::Context, window: egui::ViewportId) -> bool {
    let id = egui::Id::new("focus as the pass began").with(window);
    ctx.data(|d| d.get_temp::<Option<egui::Id>>(id))
        .flatten()
        .is_some()
}
#[test]
fn a_button_with_the_focus_keeps_only_enter() -> Result<()> {
    let mut desk = Desk::new()?;
    desk.frame(vec![event(Key::Tab, Key::Tab, false)]);
    desk.frame(vec![]);
    desk.frame(vec![]);
    assert!(has_focus(&desk.ctx, egui::ViewportId::ROOT));
    desk.press("7");
    assert!(desk.room.studio.click.on);
    desk.press("0");
    assert!(desk.plays());
    desk.press("0");
    assert!(!desk.plays() && desk.locations() == 0);
    let asked = |ctx: &egui::Context| {
        assert!(!is_typed_in(ctx));
        claim(ctx);
        pressed(ctx).is_empty()
    };
    let input = egui::RawInput {
        events: vec![key('E')],
        ..Default::default()
    };
    let _ = desk.ctx.run(input, |ctx| assert!(asked(ctx)));
    Ok(())
}
#[test]
fn a_key_of_the_keypad_is_no_part_of_a_name() -> Result<()> {
    for (name, text) in [('7', "7"), ('.', "."), ('.', ",")] {
        let mut desk = Desk::new()?;
        let studio = &mut desk.room.studio;
        studio.board.focus = super::focus::Focus::Clips;
        let clip = &mut studio.doc.as_mut().unwrap().tracks[0].clips[0];
        clip.props.name = Some(format!("{text} vocals"));
        (studio.selection, studio.span) = (None, None);
        let typed = vec![key(name), egui::Event::Text(text.into())];
        // The key comes up later, so that the text follows it at once.
        desk.time += 0.1;
        let input = egui::RawInput {
            time: Some(desk.time),
            events: typed,
            ..Default::default()
        };
        let mut own = eframe::Frame::_new_kittest();
        let studio = &mut desk.room.studio;
        let _ = desk
            .ctx
            .run(input, |ctx| eframe::App::update(studio, ctx, &mut own));
        assert_eq!(studio.click.on, name == '7');
        assert!(studio.selection.is_none() && studio.cursor == 12_000);
        assert!(studio.board.typed.0.is_empty(), "{name}");
        // What is really typed still finds it.
        let row = vec![
            event(Key::Num7, Key::Num7, false),
            egui::Event::Text(text.into()),
        ];
        desk.frame(row);
        assert!(!desk.room.studio.board.typed.0.is_empty());
    }
    Ok(())
}
#[test]
fn command_and_4_open_and_close_the_automation_window() -> Result<()> {
    let mut desk = Desk::new()?;
    let held = |place, repeat| {
        let mut key = event(Key::Num4, place, repeat);
        if let egui::Event::Key { modifiers, .. } = &mut key {
            *modifiers = egui::Modifiers::COMMAND;
        }
        vec![key]
    };
    desk.frame(held(Key::F24, false));
    assert!(desk.room.studio.floats.automation);
    // The 4 above the letters is another key, and one that is held counts once.
    desk.frame(held(Key::Num4, false));
    assert!(desk.room.studio.floats.automation);
    desk.frame(held(Key::F24, false));
    assert!(!desk.room.studio.floats.automation);
    // Alone it does what the keypad does.
    desk.press("4");
    assert!(!desk.room.studio.floats.automation);
    Ok(())
}
/// What held the session then says nothing of a key that is new.
#[test]
fn a_new_key_beside_one_that_comes_again_answers_for_itself() {
    let ctx = egui::Context::default();
    prepare(&ctx);
    let pass = |took, events| {
        let held = Held { asked: false, took };
        ctx.data_mut(|d| d.insert_temp(held_id(), held));
        let input = egui::RawInput {
            events,
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let _ = (ui.button("Play"), ui.button("Stop"));
            });
            claim(ctx);
        });
        let all = ctx.data_mut(|d| d.remove_temp::<Vec<(Pad, Held)>>(pressed_id()));
        let all = all.unwrap_or_default().into_iter();
        all.map(|(pad, held)| (pad, held.took)).collect::<Vec<_>>()
    };
    let tab = || event(Key::Tab, Key::Tab, false);
    assert_eq!(pass(false, vec![]), []);
    assert_eq!(pass(true, vec![tab(), key('3')]), []);
    // It waits once more, and the new one with it.
    assert_eq!(pass(false, vec![tab(), key('0')]), []);
    let both = [(Pad::Digit(3), true), (Pad::Digit(0), false)];
    // From one button to the next takes another pass.
    let soon = |first| {
        let mut all = pass(false, first);
        for _ in 0..3 {
            all.extend(pass(false, vec![]));
        }
        all
    };
    // They go up, or the next ones would count as held.
    let up = |name| {
        let mut up = key(name);
        if let egui::Event::Key { pressed, .. } = &mut up {
            *pressed = false;
        }
        up
    };
    assert_eq!(soon(vec![up('3'), up('0')]), both);
    assert_eq!(pass(true, vec![tab(), key('3')]), []);
    let soon = |first| {
        let mut all = pass(false, first);
        for _ in 0..3 {
            all.extend(pass(false, vec![]));
        }
        all
    };
    assert_eq!(soon(vec![key('0')]), both);
}
/// Whoever asks first for its own keys.
#[test]
fn keys_that_wait_keep_their_order() {
    let ctx = egui::Context::default();
    prepare(&ctx);
    let pass = |events| {
        let input = egui::RawInput {
            events,
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| drop(ui.button("Play")));
            if is_unsure(ctx) {
                let three = |e: &egui::Event| matches!(pad(e), Some((Pad::Digit(3), _)));
                wait(ctx, three);
            }
            claim(ctx);
        });
        pressed(&ctx)
    };
    assert_eq!(pass(vec![]), []);
    let tab = event(Key::Tab, Key::Tab, false);
    assert_eq!(pass(vec![tab, key('9'), key('3'), key('1')]), []);
    let all = [9, 3, 1].map(Pad::Digit);
    assert_eq!(pass(vec![]), all);
}

#[test]
fn locations_and_configurations_bring_back_what_they_stored() -> Result<()> {
    let mut desk = Desk::new()?;
    desk.locate();
    let windows = |desk: &mut Desk, name: char| {
        let (key, place) = match name {
            '/' => (Key::Slash, Key::F18),
            '+' => (Key::Plus, Key::Plus),
            _ => (Key::F17, Key::F17),
        };
        let key = egui::Event::Key {
            key,
            physical_key: Some(place),
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        };
        desk.frame(vec![key, egui::Event::Text(name.into())]);
    };
    let hidden = |desk: &Desk, on| {
        let mut doc = desk.room.studio.doc.clone().unwrap();
        doc.tracks[0].props.hidden = on;
        doc
    };
    // A configuration with the Mix window and the Transport.
    desk.room.studio.show.ruler_lines = true;
    desk.room.studio.show.folder_lines = true;
    desk.room.studio.view = mix::View::Mix;
    (
        desk.room.studio.floats.transport,
        desk.room.studio.show.tempo,
    ) = (true, false);
    desk.press(".7");
    windows(&mut desk, '/');
    desk.frame(vec![]);
    // The dialog stores all that the session shows now.
    let doc = hidden(&desk, true);
    let doc = desk.room.studio.doc.insert(doc);
    let name = doc.tracks[0].name.clone();
    (desk.room.studio.zoom, desk.room.studio.rolls.amounts) = (2., [500, 700]);
    desk.room.studio.heights.insert(0, 193.);
    desk.frame(vec![]);
    let stored = desk.room.studio.density();
    desk.room.studio.new_location();
    let draft = desk.room.studio.memory.dialog.as_mut().unwrap();
    draft.keep_all(7);
    desk.press("E");
    assert!(desk.room.studio.memory.dialog.is_none());
    let own = desk.room.studio.doc.as_ref().unwrap();
    let own = own.locations.iter().find(|l| l.number == 2).unwrap();
    assert!(own.general.hidden.as_ref().unwrap()[&name]);
    // It knows the track by another name too, and not one that came since.
    let doc = desk.room.studio.doc.as_mut().unwrap();
    doc.rename_tracks(&[(0, "Other".to_owned())].into())?;
    doc.add_folder("New", doc.tracks.len(), false)?;
    let new = doc.tracks.iter().position(|t| t.name == "New").unwrap();
    doc.tracks[new].props.hidden = true;
    // All of it is another way now, and comes back by the keys.
    let doc = hidden(&desk, false);
    desk.room.studio.doc = Some(doc);
    (desk.room.studio.zoom, desk.room.studio.rolls.amounts) = (1., [0, 0]);
    desk.room.studio.heights.clear();
    desk.room.studio.view = mix::View::Edit;
    (
        desk.room.studio.floats.transport,
        desk.room.studio.show.tempo,
    ) = (false, true);
    desk.room.studio.show.ruler_lines = false;
    desk.room.studio.show.folder_lines = false;
    desk.press(".2.");
    desk.frame(vec![]);
    let studio = &desk.room.studio;
    let tracks = &studio.doc.as_ref().unwrap().tracks;
    let hidden = tracks.iter().filter(|t| t.props.hidden).map(|t| &*t.name);
    assert!(hidden.eq(["Other", "New"]));
    assert_eq!(studio.rolls.amounts, [500, 700]);
    assert_eq!(studio.heights.get(&0), Some(&193.));
    assert!((studio.density() / stored - 1.).abs() < 0.01);
    assert!(studio.show.ruler_lines && studio.show.folder_lines);
    assert!(studio.view == mix::View::Mix && studio.floats.transport && !studio.show.tempo);
    // Back to how the windows were, and on to the next location.
    desk.press(".0");
    windows(&mut desk, '*');
    desk.frame(vec![]);
    assert!(!desk.room.studio.show.ruler_lines && !desk.room.studio.show.folder_lines);
    assert!(desk.room.studio.view == mix::View::Edit && desk.room.studio.show.tempo);
    desk.press(".");
    windows(&mut desk, '+');
    assert_eq!(desk.room.studio.memory.current, Some(12));
    // One without a place stays when the bars move to a later start and back.
    let mut doc = desk.room.studio.doc.clone().unwrap();
    doc.locations.push(Location {
        number: 99,
        name: "Nowhere".into(),
        general: Box::new(brotools_engine::General {
            timeless: true,
            ..Default::default()
        }),
        ..Default::default()
    });
    let along = brotools_engine::Along::Bars { samples: true };
    for to in [24_000, 0] {
        doc.move_song_start(to, along, None)?;
        let own = doc.locations.iter().find(|l| l.number == 99);
        assert_eq!(own.map(|l| l.start), Some(0));
    }
    // It is all in the file, and a session without any of it has nothing new.
    let doc = desk.room.studio.doc.clone().unwrap();
    let again = serde_json::from_str::<Session>(&serde_json::to_string(&doc)?)?;
    let mut old = serde_json::to_value(&doc)?;
    let g = &mut old["locations"][0]["general"];
    g["hidden"] = serde_json::json!(["Other"]);
    g["groups"] = serde_json::json!({"edit":[0],"mix":[]});
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("legacy.brotools");
    std::fs::write(&path, serde_json::to_vec(&old)?)?;
    let migrated = Session::load(&path)?;
    let saved = &migrated.locations[0].general;
    assert!(saved.hidden.as_ref().unwrap()["Other"]);
    assert_eq!(saved.groups.as_ref().unwrap()[&0], [true, false]);
    assert_eq!(again.locations, doc.locations);
    assert_eq!(again.grouping, doc.grouping);
    assert!(!serde_json::to_string(&Desk::new()?.room.studio.doc)?.contains("general"));
    Ok(())
}
