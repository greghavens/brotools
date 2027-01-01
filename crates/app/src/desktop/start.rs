//! Opens the main window. Its events pass through here first, as only here a
//! key of the keypad can be told from the same one in the number row, and only here the
//! Start key shows, which is Control on a Mac.
use super::*;
use eframe::UserEvent;
use egui::Modifiers;
use std::{
    collections::HashMap,
    sync::{Mutex, atomic::AtomicBool},
};
use winit::{
    application::ApplicationHandler,
    event::{DeviceEvent, DeviceId, StartCause, WindowEvent},
    event_loop::{ActiveEventLoop, EventLoop},
    keyboard::{KeyCode, ModifiersState, NativeKeyCode, PhysicalKey},
    platform::modifier_supplement::KeyEventExtModifierSupplement,
    window::WindowId,
};

/// 0 to 9, the point, Enter and Minus of the keypad, each with the place it is given
/// for the window. egui has one name for both keys otherwise.
const PLACES: [(KeyCode, KeyCode); 13] = [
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
];
/// The places of a key that came with the Start key, and of one on the keypad that did, as
/// egui has no word for that key. `tell` puts them right.
const STARTED: [KeyCode; 2] = [KeyCode::F35, KeyCode::F33];
const TOLD: [egui::Key; 2] = [egui::Key::F35, egui::Key::F33];
/// The Start key is held in the window that has the focus, and a button of the mouse went
/// down with it since the last frame.
static HELD: AtomicBool = AtomicBool::new(false);
static PRESSED: AtomicBool = AtomicBool::new(false);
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
/// Puts the Start key into what a window is told, which is ahead of all that looks at it.
fn add(events: &mut [egui::Event], now: &mut Modifiers) {
    let with = |m: &mut Modifiers| (m.ctrl, m.mac_cmd) = (true, m.command);
    let button = |e: &egui::Event| matches!(e, egui::Event::PointerButton { .. });
    let pressed = events.iter().any(button) && PRESSED.swap(false, Relaxed);
    let held = HELD.load(Relaxed);
    for event in events {
        match event {
            egui::Event::Key {
                key,
                physical_key: Some(place),
                modifiers,
                ..
            } if TOLD.contains(place) => {
                *place = match *place == TOLD[1] {
                    true => keypad::place(*key).unwrap_or(*key),
                    false => *key,
                };
                with(modifiers);
            }
            egui::Event::PointerButton { modifiers, .. } if held || pressed => with(modifiers),
            egui::Event::MouseWheel { modifiers, .. } if held => with(modifiers),
            _ => {}
        }
    }
    if held {
        with(now);
    }
}
/// For the main window.
pub(super) fn tell(input: &mut egui::RawInput) {
    add(&mut input.events, &mut input.modifiers);
}
/// For a window within its own frame.
pub(super) fn tell_window(ctx: &egui::Context) {
    ctx.input_mut(|i| {
        let mut now = i.modifiers;
        add(&mut i.events, &mut now);
        i.modifiers = now;
    });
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
    match STARTED.contains(&code) || PLACES.iter().any(|p| p.1 == code) {
        // A keyboard that really has this one, as some have F20 for the
        // microphone. It keeps its name.
        true => PhysicalKey::Unidentified(NativeKeyCode::Unidentified),
        false => PhysicalKey::Code(code),
    }
}
/// The window with the keys of the keypad marked.
/// Each window has told of what is held since it has the focus.
struct Marked<A>(A, HashMap<WindowId, ModifiersState>);
impl<A: ApplicationHandler<UserEvent>> ApplicationHandler<UserEvent> for Marked<A> {
    fn window_event(&mut self, on: &ActiveEventLoop, id: WindowId, mut event: WindowEvent) {
        match &event {
            WindowEvent::ModifiersChanged(held) => {
                self.1.insert(id, held.state());
                HELD.store(is_started(held.state()), Relaxed);
            }
            WindowEvent::Focused(_) | WindowEvent::Destroyed if self.1.remove(&id).is_some() => {
                HELD.store(false, Relaxed);
            }
            WindowEvent::MouseInput { state, .. } if state.is_pressed() => {
                PRESSED.store(HELD.load(Relaxed), Relaxed);
            }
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
            event.physical_key = match held.is_some_and(|held| is_started(*held)) {
                true => {
                    let pad = PADS.contains(&code) || PLACES.iter().any(|p| p.0 == code);
                    if !pad {
                        event.logical_key = event.key_without_modifiers();
                    }
                    // It writes nothing.
                    event.text = None;
                    PhysicalKey::Code(STARTED[usize::from(pad)])
                }
                false => place(code),
            };
        }
        self.0.window_event(on, id, event);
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
        HELD.store(false, Relaxed);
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
        // As it comes from the wrapper, where egui tells only of the other keys.
        let press = |w: &mut tools::tests::Window, key, held: Modifiers| {
            let mut input = egui::RawInput {
                events: vec![Event::Key {
                    key,
                    physical_key: Some(TOLD[usize::from(key == Key::Minus)]),
                    pressed: true,
                    repeat: false,
                    modifiers: held,
                }],
                ..Default::default()
            };
            tell(&mut input);
            w.frame(input.events);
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
        // With the Grabber a clip goes to the cursor.
        w.studio.tool = tools::Tool::Grab;
        w.studio.cursor = 24_000;
        let at = w.at(0.5, 0, 0.5);
        w.frame(vec![Event::PointerMoved(at)]);
        for pressed in [true, false] {
            w.frame(vec![Event::PointerButton {
                pos: at,
                button: PointerButton::Primary,
                pressed,
                modifiers: START,
            }]);
        }
        let doc = w.studio.doc.as_ref().ok_or("a session")?;
        assert_eq!(doc.tracks[0].clips[0].start, 24_000, "{}", w.studio.status);
        Ok(())
    }
}
