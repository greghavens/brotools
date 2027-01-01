//! Opens the main window. Its events pass through here first, as only here a
//! key of the keypad can be told from the same one in the number row.
use super::*;
use eframe::UserEvent;
use std::{collections::HashMap, sync::Mutex};
use winit::{
    application::ApplicationHandler,
    event::{DeviceEvent, DeviceId, StartCause, WindowEvent},
    event_loop::{ActiveEventLoop, EventLoop},
    keyboard::{Key, KeyCode, ModifiersState, NamedKey, NativeKeyCode, PhysicalKey},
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
/// The place of a key that is pressed with the Start key and Shift, as the window is not
/// told of Start. Only those keys have it that mean something then.
const START: KeyCode = KeyCode::F35;
/// The keys of clip gain in the official list, by what they are without Shift.
const STARTED: [&str; 10] = ["-", "=", "e", "m", ",", ".", "/", "b", "x", "c"];
/// Whether such a key is one of them. A Mac tells of its own by itself.
fn is_started(held: ModifiersState, key: &Key) -> bool {
    let known = match key {
        Key::Character(text) => STARTED.contains(&text.to_lowercase().as_str()),
        Key::Named(NamedKey::ArrowUp | NamedKey::ArrowDown) => true,
        _ => false,
    };
    cfg!(not(target_os = "macos")) && known && held == ModifiersState::SUPER | ModifiersState::SHIFT
}
/// Where the window sees a key. Only the place changes, so it types as before.
fn place(code: KeyCode) -> PhysicalKey {
    if let Some(own) = PLACES.iter().find(|p| p.0 == code) {
        return PhysicalKey::Code(own.1);
    }
    match code == START || PLACES.iter().any(|p| p.1 == code) {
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
            WindowEvent::ModifiersChanged(held) => drop(self.1.insert(id, held.state())),
            WindowEvent::Focused(_) | WindowEvent::Destroyed => drop(self.1.remove(&id)),
            _ => {}
        }
        if let WindowEvent::KeyboardInput {
            event,
            is_synthetic,
            ..
        } = &mut event
        {
            let plain = event.key_without_modifiers();
            // A key that is only told of again was not pressed here.
            let held = self.1.get(&id).filter(|_| !*is_synthetic);
            if held.is_some_and(|held| is_started(*held, &plain)) {
                (event.physical_key, event.logical_key) = (PhysicalKey::Code(START), plain);
            } else if let PhysicalKey::Code(code) = event.physical_key {
                event.physical_key = place(code);
            }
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
}
