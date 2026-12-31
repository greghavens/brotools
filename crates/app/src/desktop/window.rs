//! The shell of every window that stays open beside the main one, and the
//! controls their layouts share.
use super::*;
use skin::*;

pub(super) struct Shell<'a> {
    pub id: egui::Id,
    pub title: &'a str,
    pub size: egui::Vec2,
    pub least: egui::Vec2,
}

/// Draws a window of its own, or tells whether it stays open without being drawn. It does
/// not if it is gone: destroyed from outside, which winit answers with a panic whenever it is
/// asked for its place or size. That may happen in this very moment, or to another window
/// that eframe looks at after this one is drawn.
pub(super) fn viewport<T>(
    ctx: &egui::Context,
    id: egui::ViewportId,
    builder: egui::ViewportBuilder,
    mut add: impl FnMut(&egui::Context, egui::ViewportClass) -> T,
) -> std::result::Result<T, bool> {
    use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
    if start::any_lost(ctx) {
        // The others stay away for this frame too, and come back with the next. eframe
        // cannot turn from one to another while it lets go of one that is gone.
        ctx.request_repaint();
        let own = |i: &egui::InputState| i.raw.viewports.get(&id).cloned();
        return Err(!ctx.input(own).is_some_and(|own| own.close_requested()));
    }
    let mut out = None;
    let show = || {
        ctx.show_viewport_immediate(id, builder, |ctx, class| out = Some(add(ctx, class)));
    };
    match catch_unwind(AssertUnwindSafe(show)) {
        Err(why) if !start::was_lost(&*why) => resume_unwind(why),
        _ => out.ok_or(false),
    }
}
/// Show a window of its own, or one inside the main window where the system
/// has no others. Returns whether it stays open and a key meant for the session.
pub(super) fn show(
    ctx: &egui::Context,
    shell: &Shell<'_>,
    mut add: impl FnMut(&mut egui::Ui),
) -> (bool, Option<Action>) {
    let builder = egui::ViewportBuilder::default()
        .with_title(shell.title)
        .with_app_id("brotools")
        .with_inner_size(shell.size)
        .with_min_inner_size(shell.least)
        .with_always_on_top();
    let id = egui::ViewportId(shell.id);
    let shown = viewport(ctx, id, builder, |ctx, class| {
        if class == egui::ViewportClass::Embedded {
            let mut open = true;
            egui::Window::new(shell.title)
                .id(shell.id)
                .open(&mut open)
                .default_size(shell.size)
                .min_size(shell.least)
                .show(ctx, |ui| add(ui));
            return (open, None);
        }
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(LIST))
            .show(ctx, |ui| add(ui));
        keypad::claim(ctx);
        let typing = ctx.wants_keyboard_input();
        ctx.input_mut(|i| {
            let key = session_key(i, typing);
            (!i.viewport().close_requested(), key)
        })
    });
    shown.unwrap_or_else(|open| (open, None))
}
/// The keys that every such window has for the session. Letters typed into a
/// field are not commands.
pub(super) fn session_key(i: &mut egui::InputState, typing: bool) -> Option<Action> {
    let key = tape_key(i);
    if key.is_some() || typing {
        key
    } else if live::play_key(i) {
        Some(Action::Play)
    } else {
        let undo = struck(i, egui::Key::Z).filter(|m| m.command);
        undo.map(|held| Action::Undo(held.shift))
    }
}
/// The keys for recording, which every window of its own hears, also while
/// something is typed.
pub(super) fn tape_key(i: &mut egui::InputState) -> Option<Action> {
    tape_keys(i, cfg!(target_os = "macos"))
}
pub(super) fn tape_keys(i: &mut egui::InputState, mac: bool) -> Option<Action> {
    if live::cancel_key(i) {
        Some(Action::Cancel)
    } else if mac && live::pause_key(i) {
        // Before the windows look for Space, whatever is held with it.
        Some(Action::Pause)
    } else if live::record_key(i) {
        Some(Action::Record)
    } else {
        (presses(i, egui::Key::F11) > 0).then_some(Action::Wait)
    }
}
impl Studio {
    /// Does what a key asks for. `free` is false while a dialog or a recording
    /// holds the session. Returns whether the key stops a recording then.
    pub(super) fn window_key(&mut self, key: Action, free: bool) -> bool {
        // Only F11 asks for that here.
        if matches!(key, Action::Wait) && !self.preferences.usual.f11 {
            return false;
        }
        if self.refuse_take(&key) {
            return false;
        }
        let live = self.tape.live.is_some();
        // Cancel works even while a dialog holds the session.
        if free || live && matches!(key, Action::Record) || matches!(key, Action::Cancel) {
            self.action(key);
            return false;
        }
        matches!(key, Action::Play | Action::Record)
    }
}
/// Space counts once while it is held down, in every window and dialog, also
/// for a button that has the focus, which egui presses with every repeat. A
/// field gets its blanks as text and keeps them all. Enter goes on repeating,
/// as Step Input walks with it, until a button has the focus or Tab moves it.
/// From then on it has to go down again.
pub(super) fn space_once(ctx: &egui::Context) {
    use egui::{Event, Key};
    let drop = |ctx: &egui::Context| {
        let id = egui::Id::new("enter is spent").with(ctx.viewport_id());
        let mut spent = ctx.data(|d| d.get_temp(id)).unwrap_or(false);
        let focused = ctx.memory(|m| m.focused());
        let button = focused.is_some_and(|id| egui::TextEdit::load_state(ctx, id).is_none());
        ctx.input_mut(|i| {
            // The next button gets the focus later in this pass or in the next.
            let tab = |e: &Event| {
                matches!(
                    e,
                    Event::Key {
                        key: Key::Tab,
                        pressed: true,
                        ..
                    }
                )
            };
            let ends = button || i.events.iter().any(tab);
            spent |= ends;
            i.events.retain(|e| match e {
                Event::Key {
                    key: Key::Enter,
                    pressed: true,
                    repeat,
                    ..
                } => {
                    spent &= *repeat || ends;
                    !(*repeat && spent)
                }
                Event::Key {
                    key: Key::Space,
                    pressed: true,
                    repeat,
                    ..
                } => !repeat,
                _ => true,
            });
        });
        ctx.data_mut(|d| d.insert_temp(id, spent));
    };
    ctx.on_begin_pass("space once", std::sync::Arc::new(drop));
}
fn modal_id() -> egui::Id {
    egui::Id::new("something modal was open")
}
/// Notes in every window whether anything modal was drawn in its last pass, so
/// that a new dialog needs nothing of its own for it.
pub(super) fn note_modals(ctx: &egui::Context) {
    let note = |ctx: &egui::Context| {
        if ctx.memory(|m| m.top_modal_layer().is_some()) {
            ctx.data_mut(|d| d.insert_temp(modal_id(), true));
        }
    };
    ctx.on_begin_pass("modals", std::sync::Arc::new(note));
}
/// Whether there was one in any window since this was last asked.
pub(super) fn modal_shown(ctx: &egui::Context) -> bool {
    ctx.data_mut(|d| d.remove_temp::<bool>(modal_id()))
        .is_some()
}
/// Space as it goes down, or as it repeats, which egui itself tells.
#[cfg(test)]
pub(super) fn space_event() -> egui::Event {
    egui::Event::Key {
        key: egui::Key::Space,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Default::default(),
    }
}
/// How often a key alone went down in this frame. Holding it adds nothing.
pub(super) fn presses(i: &egui::InputState, key: egui::Key) -> usize {
    let down = |e: &&egui::Event| {
        matches!(e, egui::Event::Key { key: this, pressed: true, repeat: false, modifiers, .. }
            if *this == key && modifiers.is_none())
    };
    i.events.iter().filter(down).count()
}

/// What was held as this key went down. A quick hand has let go of everything
/// by the time the frame is drawn, so the frame's own state would mislead.
pub(super) fn struck(i: &egui::InputState, key: egui::Key) -> Option<egui::Modifiers> {
    i.events.iter().find_map(|event| match event {
        egui::Event::Key {
            key: this,
            pressed: true,
            modifiers,
            ..
        } if *this == key => Some(*modifiers),
        _ => None,
    })
}
/// What was held as this was clicked. The mouse goes by its own button, as the keys
/// can be up again by the time the frame is drawn. A click by the keyboard goes by
/// the frame, whatever the mouse did elsewhere.
pub(super) fn click_keys(press: &egui::Response) -> egui::Modifiers {
    let clicked = press.clicked_by(egui::PointerButton::Primary);
    let own = |event: &egui::Event| match event {
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers,
        } => Some((*pos, *modifiers)),
        _ => None,
    };
    press.ctx.input(|i| {
        let mut ups = i.events.iter().rev().filter_map(own);
        let last = ups.clone().next();
        let here = ups.find(|up| press.interact_rect.contains(up.0));
        let up = here.or(last).filter(|_| clicked);
        up.map_or(i.modifiers, |up| up.1)
    })
}
/// The choices of a pop-up, which scroll where the window is low.
pub(super) fn choices(press: &egui::Response, add: impl FnOnce(&mut egui::Ui)) {
    egui::Popup::menu(press).show(|ui| scrolled(ui, add));
}
/// Content of a pop-up that is never higher than its window.
pub(super) fn scrolled(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    let room = (ui.ctx().content_rect().height() - 24.).max(16.);
    egui::ScrollArea::vertical()
        .max_height(room)
        // It grows again with its window.
        .min_scrolled_height(room)
        .show(ui, |ui| {
            // A line of a menu never breaks, however narrow its window is.
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
            add(ui)
        });
}
/// A lettered button at an exact place.
pub(super) fn plate(ui: &mut egui::Ui, at: Rect, face: Key<'_>, word: &str) -> egui::Response {
    let ink = match (face.enabled && ui.is_enabled(), face.lit) {
        (false, _) => LABEL.gamma_multiply(0.45),
        (_, Some(_)) => C::WHITE,
        _ => C::from_gray(225),
    };
    let touch = key(ui, at, face);
    text(ui, at.center(), Align2::CENTER_CENTER, 10., ink, word);
    touch
}
