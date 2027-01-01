//! Opens the main window. Its events pass through here first, as only here a
//! key of the keypad can be told from the same one in the number row, and only here the
//! Start key shows, which is Control on a Mac.
use super::*;
use eframe::UserEvent;
use egui::Modifiers;
use std::{collections::HashMap, sync::Mutex};
use winit::{
    application::ApplicationHandler,
    event::{DeviceEvent, DeviceId, MouseScrollDelta, StartCause, TouchPhase, WindowEvent},
    event_loop::{ActiveEventLoop, EventLoop},
    keyboard::{Key, KeyCode, ModifiersState, NativeKey, NativeKeyCode, PhysicalKey},
    platform::modifier_supplement::KeyEventExtModifierSupplement,
    window::WindowId,
};

/// 0 to 9, the point, Enter, Minus, Star and Slash of the keypad, each with the place it is given
/// for the window. egui has one name for both keys otherwise.
const PLACES: [(KeyCode, KeyCode); 15] = [
    (KeyCode::Numpad0, KeyCode::F20),
    (KeyCode::Numpad1, KeyCode::F21),
    (KeyCode::Numpad2, KeyCode::F22),
    (KeyCode::Numpad3, KeyCode::F23),
    (KeyCode::Numpad4, KeyCode::F24),
    (KeyCode::Numpad5, KeyCode::F25),
    (KeyCode::Numpad6, KeyCode::F26),
    (KeyCode::Numpad7, KeyCode::F27),
    (KeyCode::Numpad8, KeyCode::F28),
    (KeyCode::Numpad9, KeyCode::F29),
    (KeyCode::NumpadDecimal, KeyCode::F30),
    (KeyCode::NumpadEnter, KeyCode::F31),
    (KeyCode::NumpadSubtract, KeyCode::F32),
    (KeyCode::NumpadMultiply, KeyCode::F17),
    (KeyCode::NumpadDivide, KeyCode::F18),
];
type Clip = (&'static str, KeyCode, egui::Key, egui::Key);
/// Cut, Copy and Paste with the Start key, each with the place it is given for the window,
/// or egui would make them what they are without it and drop the rest that is held.
const CLIPS: [Clip; 3] = [
    ("x", KeyCode::F33, egui::Key::F33, egui::Key::X),
    ("c", KeyCode::F34, egui::Key::F34, egui::Key::C),
    ("v", KeyCode::F35, egui::Key::F35, egui::Key::V),
];
/// By the letter, or by its place where the layout has no such letters.
fn clip_of(own: &str, code: KeyCode) -> Option<&'static Clip> {
    let own = match (own.is_ascii(), code) {
        (false, KeyCode::KeyX) => "x",
        (false, KeyCode::KeyC) => "c",
        (false, KeyCode::KeyV) => "v",
        _ => own,
    };
    CLIPS.iter().find(|c| c.0.eq_ignore_ascii_case(own))
}
/// Says among the events of a window that the Start key went down or up, as egui has no
/// word for it: a wheel that turned by nothing, with signs that no mouse has.
fn marker(down: bool) -> [f32; 2] {
    [-0., if down { -0. } else { 0. }]
}
/// Comes ahead of a press that may cut, copy or paste, as what egui makes of those does not say
/// what was held. This does.
const CLIPPED: [f32; 2] = [0., -0.];
pub(super) fn clipped(event: &egui::Event) -> Option<Modifiers> {
    match event {
        egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta,
            modifiers,
        } if [delta.x, delta.y].map(f32::to_bits) == CLIPPED.map(f32::to_bits) => Some(*modifiers),
        _ => None,
    }
}
/// What a window was told of so far: whether the Start key is held, and what was held as
/// the mouse button went down.
#[derive(Clone, Copy, Default)]
struct Known {
    start: bool,
    press: Modifiers,
}
fn known(ctx: &egui::Context, window: egui::ViewportId) -> Option<Known> {
    ctx.data(|d| d.get_temp(egui::Id::new("start key").with(window)))
}
/// What was held as the mouse button went down, maybe some frames ago.
pub(super) fn pressed_with(ctx: &egui::Context) -> Modifiers {
    known(ctx, ctx.viewport_id()).map_or_else(|| ctx.input(|i| i.modifiers), |k| k.press)
}
/// What the official list has as Control on a Mac and as the Start key elsewhere. Ask
/// `exact` and `is_held`, as elsewhere egui calls the Control key that.
pub(super) const START: Modifiers = Modifiers::CTRL;
/// As a Mac tells it: `ctrl` is Start, and `command` what most shortcuts have.
fn told(held: Modifiers) -> Modifiers {
    let plain = cfg!(not(target_os = "macos")) && held.command && !held.mac_cmd;
    Modifiers {
        ctrl: held.ctrl && !plain,
        ..held
    }
}
/// Whether these are held and no others.
pub(super) fn exact(held: Modifiers, wanted: Modifiers) -> bool {
    let keys = |m: Modifiers| (m.alt, m.shift, m.ctrl, m.command);
    keys(told(held)) == keys(wanted)
}
pub(super) fn is_held(held: Modifiers) -> bool {
    told(held).ctrl
}
/// Gives each event the Start key as it was at that moment, ahead of all that looks at it.
fn add(
    ctx: &egui::Context,
    window: egui::ViewportId,
    events: &mut Vec<egui::Event>,
    now: &mut Modifiers,
) {
    use egui::Event;
    let mut known = known(ctx, window).unwrap_or_default();
    events.retain_mut(|event| {
        let held = match event {
            Event::MouseWheel {
                delta, modifiers, ..
            } => {
                let turned = [delta.x, delta.y].map(f32::to_bits);
                let same = |down: &bool| marker(*down).map(f32::to_bits) == turned;
                if let Some(down) = [true, false].into_iter().find(same) {
                    known.start = down;
                    return false;
                }
                modifiers
            }
            Event::WindowFocused(_) => {
                known = Known::default();
                return true;
            }
            // Other keys for these have no command with Start.
            Event::Copy | Event::Cut | Event::Paste(_) => return !known.start,
            Event::Key { key, modifiers, .. } => {
                if let Some(clip) = CLIPS.iter().find(|c| c.2 == *key) {
                    *key = clip.3;
                }
                modifiers
            }
            Event::PointerButton { modifiers, .. } => modifiers,
            _ => return true,
        };
        if known.start {
            (held.ctrl, held.mac_cmd) = (true, held.command);
        }
        if let Event::PointerButton {
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers,
            ..
        } = event
        {
            known.press = *modifiers;
        }
        true
    });
    if known.start {
        (now.ctrl, now.mac_cmd) = (true, now.command);
    }
    ctx.data_mut(|d| d.insert_temp(egui::Id::new("start key").with(window), known));
}
/// For the main window.
pub(super) fn tell(ctx: &egui::Context, input: &mut egui::RawInput) {
    add(
        ctx,
        input.viewport_id,
        &mut input.events,
        &mut input.modifiers,
    );
}
/// For a window within its own frame.
pub(super) fn tell_window(ctx: &egui::Context) {
    let (mut events, mut now) = ctx.input_mut(|i| (std::mem::take(&mut i.events), i.modifiers));
    add(ctx, ctx.viewport_id(), &mut events, &mut now);
    key_table::translate(ctx, ctx.viewport_id(), &mut events);
    ctx.input_mut(|i| (i.events, i.modifiers) = (events, now));
}
/// Takes keys with Start out of the input that nothing has a use for, before they do what
/// they do without it.
pub(super) fn drop_rest(i: &mut egui::InputState) {
    i.events.retain(|event| match event {
        egui::Event::Key { modifiers, .. } => !is_held(*modifiers),
        _ => true,
    });
}
/// The keys of the keypad that are no others.
const PADS: [KeyCode; 3] = [
    KeyCode::NumpadAdd,
    KeyCode::NumpadMultiply,
    KeyCode::NumpadDivide,
];
/// A Mac tells of its own by itself.
fn is_started(held: ModifiersState) -> bool {
    cfg!(not(target_os = "macos")) && held.super_key()
}
/// Where the window sees a key. Only the place changes, so it types as before.
fn place(code: KeyCode) -> PhysicalKey {
    if let Some(own) = PLACES.iter().find(|p| p.0 == code) {
        return PhysicalKey::Code(own.1);
    }
    match CLIPS.iter().any(|c| c.1 == code) || PLACES.iter().any(|p| p.1 == code) {
        // A keyboard that really has this one, as some have F20 for the
        // microphone. It keeps its name.
        true => PhysicalKey::Unidentified(NativeKeyCode::Unidentified),
        false => PhysicalKey::Code(code),
    }
}
/// The screens in pixels, as the main window got the focus or moved last.
static SCREENS: Mutex<Vec<egui::Rect>> = Mutex::new(Vec::new());
pub(super) fn screens() -> Vec<egui::Rect> {
    SCREENS.lock().map_or_else(|_| vec![], |all| all.clone())
}
fn note_screens(on: &ActiveEventLoop) {
    let all = on.available_monitors().map(|m| {
        let (at, size) = (m.position(), m.size());
        let at = egui::pos2(at.x as f32, at.y as f32);
        egui::Rect::from_min_size(at, egui::vec2(size.width as f32, size.height as f32))
    });
    if let Ok(mut own) = SCREENS.lock() {
        *own = all.collect();
    }
}
/// The window with the keys of the keypad marked.
/// Each window has told of what is held since it has the focus.
struct Marked<A>(A, HashMap<WindowId, ModifiersState>);
impl<A: ApplicationHandler<UserEvent>> ApplicationHandler<UserEvent> for Marked<A> {
    fn window_event(&mut self, on: &ActiveEventLoop, id: WindowId, mut event: WindowEvent) {
        let wheel = |[x, y]: [f32; 2]| WindowEvent::MouseWheel {
            device_id: DeviceId::dummy(),
            delta: MouseScrollDelta::LineDelta(x, y),
            phase: TouchPhase::Moved,
        };
        if matches!(
            event,
            WindowEvent::Focused(true)
                | WindowEvent::Moved(_)
                | WindowEvent::ScaleFactorChanged { .. }
        ) {
            note_screens(on);
        }
        // After what it tells of, as what was held before belongs to that.
        let mut turned = None;
        match &event {
            WindowEvent::ModifiersChanged(held) => {
                let was = self.1.insert(id, held.state());
                let down = is_started(held.state());
                turned = (was.is_some_and(is_started) != down).then_some(down);
            }
            WindowEvent::Focused(_) | WindowEvent::Destroyed => _ = self.1.remove(&id),
            _ => {}
        }
        if let WindowEvent::KeyboardInput {
            event,
            is_synthetic,
            ..
        } = &mut event
            && let PhysicalKey::Code(code) = event.physical_key
        {
            // A key that is only told of again was not pressed here.
            let held = self.1.get(&id).filter(|_| !*is_synthetic);
            let held = held.copied().unwrap_or_default();
            let pad = PADS.contains(&code) || PLACES.iter().any(|p| p.0 == code);
            event.physical_key = place(code);
            if is_started(held) {
                // It writes nothing.
                event.text = None;
                if !pad {
                    event.logical_key = event.key_without_modifiers();
                }
            }
            let mac = cfg!(target_os = "macos") && held.control_key();
            if (is_started(held) || mac)
                && let Key::Character(own) = event.key_without_modifiers()
                && let Some(clip) = clip_of(&own, code)
            {
                event.logical_key = Key::Unidentified(NativeKey::Unidentified);
                event.physical_key = PhysicalKey::Code(clip.1);
            }
        }
        if let WindowEvent::KeyboardInput { event, .. } = &event
            && let (Key::Character(own), true) = (&event.logical_key, event.state.is_pressed())
            && let PhysicalKey::Code(code) = event.physical_key
            && clip_of(own, code).is_some()
            && self
                .1
                .get(&id)
                .is_some_and(|m| m.control_key() || m.super_key())
        {
            self.0.window_event(on, id, wheel(CLIPPED));
        }
        self.0.window_event(on, id, event);
        if let Some(down) = turned {
            self.0.window_event(on, id, wheel(marker(down)));
        }
    }
    fn new_events(&mut self, on: &ActiveEventLoop, cause: StartCause) {
        self.0.new_events(on, cause);
    }
    fn resumed(&mut self, on: &ActiveEventLoop) {
        self.0.resumed(on);
    }
    fn user_event(&mut self, on: &ActiveEventLoop, event: UserEvent) {
        self.0.user_event(on, event);
    }
    fn device_event(&mut self, on: &ActiveEventLoop, id: DeviceId, event: DeviceEvent) {
        self.0.device_event(on, id, event);
    }
    fn about_to_wait(&mut self, on: &ActiveEventLoop) {
        self.0.about_to_wait(on);
    }
    fn suspended(&mut self, on: &ActiveEventLoop) {
        self.1.clear();
        self.0.suspended(on);
    }
    fn exiting(&mut self, on: &ActiveEventLoop) {
        self.0.exiting(on);
    }
    fn memory_warning(&mut self, on: &ActiveEventLoop) {
        self.0.memory_warning(on);
    }
}

/// eframe tells only its log why it gave up. That one line is kept.
struct Reason(Mutex<Option<String>>);
static REASON: Reason = Reason(Mutex::new(None));
const GAVE_UP: &str = "Exiting because of error: ";
impl log::Log for Reason {
    fn enabled(&self, about: &log::Metadata<'_>) -> bool {
        about.level() == log::Level::Error && about.target().starts_with("eframe::")
    }
    fn log(&self, record: &log::Record<'_>) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let line = record.args().to_string();
        if let Some(why) = line.strip_prefix(GAVE_UP)
            && let Ok(mut kept) = self.0.lock()
        {
            kept.get_or_insert(why.to_owned());
        }
    }
    fn flush(&self) {}
}

/// Runs until the window is closed. An error is why it is not open, or no
/// longer.
pub(super) fn run(options: eframe::NativeOptions, app: eframe::AppCreator<'_>) -> Result<()> {
    if log::set_logger(&REASON).is_ok() {
        log::set_max_level(log::LevelFilter::Error);
    }
    // In the words that eframe has for it.
    let told = |e| eframe::Error::from(e).to_string();
    let events = EventLoop::<UserEvent>::with_user_event();
    let events = { events }.build().map_err(told)?;
    let opened = std::rc::Rc::new(std::cell::Cell::new(false));
    let seen = opened.clone();
    let app: eframe::AppCreator<'_> = Box::new(move |cc| {
        seen.set(true);
        app(cc)
    });
    let window = eframe::create_native("Bro Tools", options, app, &events);
    events
        .run_app(&mut Marked(window, HashMap::new()))
        .map_err(told)?;
    let why = REASON.0.lock().ok().and_then(|mut kept| kept.take());
    match why {
        Some(why) => Err(why.into()),
        None if !opened.get() => Err("the window did not open".into()),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use log::Log;

    #[test]
    fn only_the_keypad_has_the_places_it_is_known_by() {
        let mut seen = std::collections::HashSet::new();
        for (pad, mark) in PLACES {
            assert_eq!(place(pad), PhysicalKey::Code(mark));
            assert!(seen.insert(mark));
            // The key itself has no place, whatever it is called.
            assert!(matches!(place(mark), PhysicalKey::Unidentified(_)));
        }
        for code in [KeyCode::Digit0, KeyCode::Enter, KeyCode::Period] {
            assert_eq!(place(code), PhysicalKey::Code(code));
        }
        for code in [KeyCode::NumpadAdd, KeyCode::F12, KeyCode::F19] {
            assert_eq!(place(code), PhysicalKey::Code(code));
        }
    }
    #[test]
    fn only_the_line_of_eframe_that_tells_why_is_kept() {
        let log = Reason(Mutex::new(None));
        let tell = |level, target, line: &str| {
            let mut record = log::Record::builder();
            log.log(
                &record
                    .level(level)
                    .target(target)
                    .args(format_args!("{line}"))
                    .build(),
            );
        };
        let why = "Exiting because of error: no such display";
        tell(log::Level::Error, "cpal", why);
        tell(log::Level::Warn, "eframe::native::run", why);
        tell(log::Level::Error, "eframe::native::run", "something else");
        assert!(log.0.lock().unwrap().is_none());
        tell(log::Level::Error, "eframe::native::run", why);
        tell(
            log::Level::Error,
            "eframe::native::run",
            "Exiting because of error: later",
        );
        let kept = log.0.lock().unwrap().clone();
        assert_eq!(kept.as_deref(), Some("no such display"));
    }
    #[test]
    fn start_reaches_its_commands_and_nothing_else() -> Result<()> {
        use egui::{Event, Key, PointerButton};
        let mut w = tools::tests::Window::new()?;
        // As it comes from the wrapper, where egui tells only of the other keys. Start is up
        // again before the picture.
        let turn = |down| Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: marker(down).into(),
            modifiers: Modifiers::NONE,
        };
        let send = |w: &mut tools::tests::Window, mut events: Vec<Event>| {
            events.insert(0, turn(true));
            events.push(turn(false));
            let mut input = egui::RawInput {
                events,
                ..Default::default()
            };
            tell(&w.ctx, &mut input);
            assert!(!is_held(input.modifiers));
            w.quick(input.events);
        };
        let press = |w: &mut tools::tests::Window, key, held: Modifiers| {
            let event = |pressed| Event::Key {
                key,
                physical_key: (key == Key::Minus).then_some(Key::F32),
                pressed,
                repeat: false,
                modifiers: held,
            };
            send(w, vec![event(true), event(false)]);
        };
        let (none, all, alt) = (Modifiers::NONE, Modifiers::COMMAND, Modifiers::ALT);
        w.studio.pick_clip(0, 0);
        let before = w.studio.doc.clone();
        // Neither of these has one, and both would delete or leave without it.
        press(&mut w, Key::Delete, none);
        press(&mut w, Key::M, all);
        assert!(w.studio.doc == before);
        press(&mut w, Key::ArrowUp, none);
        assert_eq!(w.studio.heights.get(&0), Some(&193.));
        w.studio.grid = brotools_engine::midi::Grid::Quarter;
        press(&mut w, Key::Minus, alt);
        assert!(w.studio.grid == brotools_engine::midi::Grid::Eighth);
        assert!(w.studio.doc == before);
        press(&mut w, Key::P, all);
        assert!(w.studio.dynamic.on);
        press(&mut w, Key::P, all);
        press(&mut w, Key::ArrowRight, all);
        assert!(w.studio.auto_lanes.view(0).is_some());
        press(&mut w, Key::ArrowLeft, all);
        assert!(w.studio.auto_lanes.view(0).is_none());
        {
            let mut w = tools::tests::Window::new()?;
            w.studio.doc.as_mut().unwrap().tracks[0]
                .inserts
                .extend(["notestack", "trim"].map(brotools_engine::plugins::Insert::new));
            w.studio.heights.insert(0, 193.);
            w.frame(vec![]);
            let pos = w
                .shapes(vec![])
                .into_iter()
                .find_map(|s| match s {
                    egui::Shape::Text(t) if t.galley.text() == "waveform" => {
                        Some(t.pos + t.galley.size() * 0.5)
                    }
                    _ => None,
                })
                .ok_or("missing Track View")?;
            w.frame(vec![Event::PointerMoved(pos)]);
            for pressed in [true, false] {
                send(
                    &mut w,
                    vec![Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: all | alt | Modifiers::SHIFT,
                    }],
                );
            }
            assert!(w.studio.rack.open.is_empty());
            w.frame(vec![Event::Key {
                key: Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: none,
            }]);
            w.frame(vec![Event::PointerMoved(pos)]);
            for pressed in [true, false] {
                send(
                    &mut w,
                    vec![Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: all | alt,
                    }],
                );
            }
            assert!(
                matches!(
                    w.studio.rack.open.first().and_then(|r| r.question.as_ref()),
                    Some(plugins::Question::Automation(_))
                ),
                "{}",
                w.studio.status
            );
            assert_eq!(w.studio.rack.open[0].slot, 1);
            w.studio.ask_automation(0)?;
            assert_eq!(w.studio.rack.open.len(), 1);
            w.studio.rack.open.clear();
            w.studio.rack.beside(0, 0);
            w.studio.rack.open[0].question = Some(plugins::Question::Name {
                typed: "pending".into(),
                error: String::new(),
            });
            w.studio.ask_automation(0)?;
            assert_eq!(w.studio.rack.open.len(), 2);
            assert!(
                matches!(&w.studio.rack.open[0].question,Some(plugins::Question::Name{typed,..}) if typed=="pending")
            );
        }
        // With the Grabber a clip goes to the cursor.
        w.studio.tool = tools::Tool::Grab;
        w.studio.put_insertion(24_000);
        let at = w.at(0.5, 0, 0.5);
        w.frame(vec![Event::PointerMoved(at)]);
        for pressed in [true, false] {
            send(
                &mut w,
                vec![Event::PointerButton {
                    pos: at,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: none,
                }],
            );
        }
        let doc = w.studio.doc.as_ref().ok_or("a session")?;
        assert_eq!(doc.tracks[0].clips[0].start, 24_000, "{}", w.studio.status);
        let mut w = tools::tests::Window::new()?;
        let mut doc = w.studio.doc.clone().unwrap();
        doc.move_to_new_folder(&[0].into(), "Outer", false, false)?;
        doc.move_to_new_folder(&[1].into(), "Inner", false, false)?;
        doc.locations.push(brotools_engine::Location {
            name: "Guide".into(),
            start: 12000,
            end: None,
            number: 1,
            comments: String::new(),
            general: Box::new(brotools_engine::General {
                marker_folder: Some("Outer".into()),
                ..Default::default()
            }),
        });
        w.studio
            .refresh(doc, w.studio.path.clone(), w.studio.pool.clone())?;
        let ink = egui::Color32::from_rgba_unmultiplied(232, 196, 60, 155);
        let lines = |w: &mut tools::tests::Window| {
            let own = |s: &&egui::Shape| matches!(s, egui::Shape::LineSegment { stroke, .. } if stroke.color == ink);
            w.shapes(vec![]).iter().filter(own).count()
        };
        press(&mut w, Key::R, all | alt);
        assert!(w.studio.show.ruler_lines);
        assert_eq!(lines(&mut w), 0);
        press(&mut w, Key::F, all | alt);
        assert_eq!(lines(&mut w), 3);
        w.studio
            .doc
            .as_mut()
            .unwrap()
            .open_folders(&[1].into(), false)?;
        assert_eq!(lines(&mut w), 2);
        let flag = egui::pos2(w.at(0.25, 0, 0.).x, w.studio.show.rulers() - 9.);
        let click_flag = |w: &mut tools::tests::Window, modifiers| {
            w.frame(vec![Event::PointerMoved(flag)]);
            for pressed in [true, false] {
                send(
                    w,
                    vec![Event::PointerButton {
                        pos: flag,
                        button: PointerButton::Primary,
                        pressed,
                        modifiers,
                    }],
                );
            }
        };
        click_flag(&mut w, none);
        assert!(w.studio.memory.dialog.take().is_some());
        for (held, expected) in [(none, 6000), (all, 18000)] {
            w.studio.span = Some(tools::Span::over(0..=0, &(6000..18000)));
            click_flag(&mut w, held);
            let marker =
                |w: &tools::tests::Window| w.studio.doc.as_ref().unwrap().locations[0].start;
            assert_eq!(marker(&w), expected);
            w.studio.run(Action::Undo(false))?;
            assert_eq!(marker(&w), 12000);
        }
        w.studio.show.markers = false;
        assert_eq!(lines(&mut w), 0);
        let mut w = tools::tests::Window::new()?;
        let name = w.studio.doc.as_ref().unwrap().tracks[0].name.clone();
        w.studio.marker_at(12000, Some(name));
        let labels = |w: &mut tools::tests::Window| {
            w.shapes(vec![])
                .iter()
                .filter(|s| matches!(s,egui::Shape::Text(t) if t.galley.text()=="Marker 1"))
                .count()
        };
        assert_eq!(labels(&mut w), 1);
        w.studio.show.markers = false;
        assert_eq!(labels(&mut w), 0);
        let mut w = tools::tests::Window::new()?;
        let double = |w: &mut tools::tests::Window, pos, held| {
            w.time += 0.4;
            w.frame(vec![Event::PointerMoved(pos)]);
            for pressed in [true, false, true, false] {
                w.time -= 0.36;
                send(
                    w,
                    vec![Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: held,
                    }],
                );
            }
        };
        w.studio.tool = tools::Tool::Zoom;
        let from = w.at(0.5, 0, 0.5);
        let drag = |w: &mut tools::tests::Window, to, cancel| {
            w.frame(vec![Event::PointerMoved(from)]);
            send(
                w,
                vec![Event::PointerButton {
                    pos: from,
                    button: PointerButton::Primary,
                    pressed: true,
                    modifiers: none,
                }],
            );
            w.time += 1.;
            w.frame(vec![]);
            w.frame(vec![Event::PointerMoved(to)]);
            if cancel {
                assert_eq!(w.studio.zooming.waveform(0), 2.);
                w.frame(vec![Event::Key {
                    key: Key::Escape,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: none,
                }]);
            }
            w.frame(vec![Event::PointerButton {
                pos: to,
                button: PointerButton::Primary,
                pressed: false,
                modifiers: none,
            }]);
        };
        drag(&mut w, from + egui::vec2(0., -30.), false);
        assert_eq!(w.studio.zooming.waveform(0), 2.);
        assert_eq!(w.studio.zooming.waveform(1), 1.);
        assert_eq!(w.studio.zoom, 1.);
        w.studio.look(zooming::Look::Back);
        assert_eq!(w.studio.zooming.waveform(0), 1.);
        drag(&mut w, from + egui::vec2(30., 0.), false);
        assert_eq!(w.studio.zoom, 2.);
        w.studio.look(zooming::Look::Back);
        assert_eq!(w.studio.zoom, 1.);
        drag(&mut w, from + egui::vec2(0., -30.), true);
        assert_eq!(w.studio.zooming.waveform(0), 1.);
        let mut elastic = tools::tests::Window::new()?;
        elastic
            .studio
            .choose_elastic(0, Some(brotools_engine::Elastic::Polyphonic))?;
        elastic.studio.process_elastic(0, true)?;
        elastic
            .studio
            .warp(vec![((0, 0), brotools_engine::WarpEdit::Add(24000))])?;
        let before = elastic.studio.doc.clone().unwrap();
        for tool in [tools::Tool::Grab, tools::Tool::Pencil] {
            elastic.studio.tool = tool;
            elastic.studio.view_warps(0, true);
            elastic.frame(vec![Event::PointerMoved(from)]);
            send(
                &mut elastic,
                vec![Event::PointerButton {
                    pos: from,
                    button: PointerButton::Primary,
                    pressed: true,
                    modifiers: none,
                }],
            );
            let to = elastic.at(0.65, 0, 0.5);
            elastic.frame(vec![Event::PointerMoved(from.lerp(to, 0.5))]);
            elastic.frame(vec![Event::PointerMoved(to)]);
            elastic.frame(vec![Event::PointerButton {
                pos: to,
                button: PointerButton::Primary,
                pressed: false,
                modifiers: none,
            }]);
            let clip = &elastic.studio.doc.as_ref().unwrap().tracks[0].clips[0];
            let warp = clip.props.warp.as_ref().unwrap();
            assert_eq!(warp.marks[0].at, 24000);
            assert!(
                warp.handles()[0].at.abs_diff(31200) < 100,
                "{}",
                elastic.studio.status
            );
            elastic.studio.run(Action::Undo(false))?;
            assert_eq!(elastic.studio.doc.as_ref(), Some(&before));
        }
        elastic.studio.tool = tools::Tool::Grab;
        elastic.studio.marker_view(0, true, true);
        let here = elastic.at(0.25, 0, 0.5);
        elastic.frame(vec![Event::PointerMoved(here)]);
        for pressed in [true, false] {
            send(
                &mut elastic,
                vec![Event::PointerButton {
                    pos: here,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: none,
                }],
            );
        }
        let clip = &elastic.studio.doc.as_ref().unwrap().tracks[0].clips[0];
        assert_eq!(clip.props.events.len(), 1, "{}", elastic.studio.status);
        assert!(clip.props.events.first().unwrap().abs_diff(12000) < 100);
        assert_eq!(clip.props.warp, before.tracks[0].clips[0].props.warp);
        elastic.studio.run(Action::Undo(false))?;
        assert_eq!(elastic.studio.doc.as_ref(), Some(&before));
        let blank = egui::pos2(950., 535.);
        double(&mut w, blank, alt);
        assert_eq!(w.studio.doc.as_ref().unwrap().tracks.len(), 2);
        double(&mut w, blank, none);
        let tracks = &w.studio.doc.as_ref().unwrap().tracks;
        assert_eq!(tracks.len(), 3);
        assert!(tracks[2].routing.auxiliary && tracks[2].pan.unwrap().right.is_some());
        w.studio.add_track_of(None, "audio", false)?;
        w.studio.view = mix::View::Mix;
        w.frame(vec![]);
        double(&mut w, blank, none);
        let tracks = &w.studio.doc.as_ref().unwrap().tracks;
        assert_eq!(tracks.len(), 5);
        assert!(tracks[4].routing.auxiliary && tracks[4].pan.unwrap().right.is_none());
        Ok(())
    }
}
