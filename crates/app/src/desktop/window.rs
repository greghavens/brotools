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
    ctx.show_viewport_immediate(id, builder, |ctx, class| {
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
        // Letters typed into a field are not commands.
        let typing = ctx.wants_keyboard_input();
        ctx.input_mut(|i| {
            let key = if live::cancel_key(i) {
                Some(Action::Cancel)
            } else if live::record_key(i) {
                Some(Action::Record)
            } else if typing {
                None
            } else if i.key_pressed(egui::Key::Space) {
                Some(Action::Play)
            } else if i.modifiers.command && i.key_pressed(egui::Key::Z) {
                Some(Action::Undo(i.modifiers.shift))
            } else {
                None
            };
            (!i.viewport().close_requested(), key)
        })
    })
}

/// The choices of a pop-up, which scroll where the window is low.
pub(super) fn choices(press: &egui::Response, add: impl FnOnce(&mut egui::Ui)) {
    let room = press.ctx.content_rect().height();
    egui::Popup::menu(press).show(|ui| {
        egui::ScrollArea::vertical()
            .max_height((room - 24.).max(80.))
            .show(ui, add);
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
