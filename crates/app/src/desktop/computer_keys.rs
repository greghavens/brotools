//! A local MIDI source. Each press keeps its original pitch until released.
use super::egui;
use egui::{Align2, Color32 as C, Context, Event, FontId, Key, Modifiers, Rect, Vec2, pos2, vec2};
pub(super) const PORT: &str = "MIDI Keyboard";
const KEYS: [Key; 13] = [
    Key::A,
    Key::W,
    Key::S,
    Key::E,
    Key::D,
    Key::F,
    Key::T,
    Key::G,
    Key::Y,
    Key::H,
    Key::U,
    Key::J,
    Key::K,
];
const MOUSE: usize = KEYS.len();
type Output = Vec<[u8; 3]>;
pub(super) struct Keyboard {
    pub open: bool,
    base: u8,
    velocity: u8,
    held: [Option<u8>; MOUSE + 1],
}
impl Default for Keyboard {
    fn default() -> Self {
        Self {
            open: false,
            base: 60,
            velocity: 100,
            held: [None; MOUSE + 1],
        }
    }
}
impl Keyboard {
    fn play(&mut self, source: usize, next: Option<u8>, out: &mut Output) {
        if self.held[source] == next {
            return;
        }
        if let Some(old) = self.held[source].take()
            && !self.held.contains(&Some(old))
        {
            out.push([0x80, old, 0]);
        }
        if let Some(n) = next {
            if !self.held.contains(&Some(n)) {
                out.push([0x90, n, self.velocity]);
            }
            self.held[source] = Some(n);
        }
    }
    fn silence(&mut self, out: &mut Output) {
        for n in 0..=MOUSE {
            self.play(n, None, out);
        }
    }
    fn change(&mut self, key: Key) -> bool {
        match key {
            Key::Z => self.base = self.base.saturating_sub(12),
            Key::X => self.base = (self.base + 12).min(108),
            Key::C => self.velocity = (self.velocity - 1).max(1),
            Key::V => self.velocity = (self.velocity + 1).min(127),
            _ => return false,
        }
        true
    }
    pub fn frame(&mut self, ctx: &Context, free: bool) -> Output {
        let mut out = Vec::new();
        let available = free && ctx.input(|i| i.focused && !i.viewport().close_requested());
        let typing = ctx.wants_keyboard_input() || super::keypad::is_typed_in(ctx);
        if available && !typing {
            ctx.input_mut(|i| {
                i.events.retain(|event| {
                    if let Event::Key {
                        key: Key::K,
                        pressed: true,
                        modifiers,
                        repeat,
                        ..
                    } = event
                        && super::start::exact(*modifiers, Modifiers::SHIFT)
                    {
                        if !repeat {
                            self.open = !self.open;
                        }
                        return false;
                    }
                    true
                })
            });
        }
        if !self.open || !available || typing {
            self.silence(&mut out);
        }
        if !self.open || !free {
            return out;
        }
        if available && !typing {
            ctx.input_mut(|i| {
                let mut text = None;
                i.events.retain(|e| {
                    if let Event::Text(s) = e
                        && text
                            .take()
                            .is_some_and(|key: Key| s.eq_ignore_ascii_case(key.name()))
                    {
                        return false;
                    }
                    let Event::Key {
                        key,
                        pressed,
                        modifiers,
                        repeat,
                        ..
                    } = *e
                    else {
                        return true;
                    };
                    if pressed && !modifiers.is_none() {
                        return true;
                    }
                    if let Some(n) = KEYS.iter().position(|k| *k == key) {
                        if !pressed && self.held[n].is_none() {
                            return true;
                        }
                        if !repeat || !pressed {
                            self.play(n, pressed.then_some(self.base + n as u8), &mut out);
                        }
                    } else if !pressed || !self.change(key) {
                        return true;
                    }
                    text = pressed.then_some(key);
                    false
                });
            });
        }
        let mut open = true;
        egui::Window::new(PORT)
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_pos(pos2(210., 280.))
            .show(ctx, |ui| {
                ui.add_enabled_ui(available, |ui| {
                    ui.horizontal(|ui| {
                        if ui.button("Z −").clicked() {
                            self.change(Key::Z);
                        }
                        ui.label(brotools_engine::key_name(self.base, false));
                        if ui.button("X +").clicked() {
                            self.change(Key::X);
                        }
                        ui.separator();
                        ui.label("Velocity");
                        if ui.button("C −").clicked() {
                            self.change(Key::C);
                        }
                        ui.label(self.velocity.to_string());
                        if ui.button("V +").clicked() {
                            self.change(Key::V);
                        }
                    });
                    let (area, touch) =
                        ui.allocate_exact_size(vec2(352., 116.), egui::Sense::click_and_drag());
                    let mut keys = Vec::with_capacity(KEYS.len());
                    for (white, n) in [0, 2, 4, 5, 7, 9, 11, 12].into_iter().enumerate() {
                        let left = area.left() + 44. * white as f32;
                        keys.push((
                            n,
                            Rect::from_min_size(pos2(left, area.top()), vec2(43., area.height())),
                            false,
                        ));
                    }
                    for (n, gap) in [(1, 1.), (3, 2.), (6, 4.), (8, 5.), (10, 6.)] {
                        let left = area.left() + gap * 44. - 13.;
                        keys.push((
                            n,
                            Rect::from_min_size(pos2(left, area.top()), vec2(26., 69.)),
                            true,
                        ));
                    }
                    let at = touch
                        .interact_pointer_pos()
                        .and_then(|p| keys.iter().rev().find(|(_, r, _)| r.contains(p)))
                        .map(|(n, _, _)| self.base + *n);
                    let down =
                        touch.is_pointer_button_down_on() && ui.input(|i| i.pointer.primary_down());
                    if available && (down || touch.clicked()) {
                        self.play(MOUSE, at, &mut out);
                    }
                    if !down {
                        self.play(MOUSE, None, &mut out);
                    }
                    for (n, r, black) in keys {
                        let lit = self.held.contains(&Some(self.base + n));
                        let fill = if lit {
                            C::from_rgb(85, 174, 238)
                        } else if black {
                            C::from_gray(26)
                        } else {
                            C::from_gray(236)
                        };
                        ui.painter().rect_filled(r, 2., fill);
                        let ink = if black && !lit { C::WHITE } else { C::BLACK };
                        ui.painter().text(
                            r.center_bottom() - Vec2::Y * 6.,
                            Align2::CENTER_BOTTOM,
                            KEYS[usize::from(n)].name(),
                            FontId::proportional(13.),
                            ink,
                        );
                    }
                    ui.small("Use All as the track input. Arm the track and enable MIDI Thru.");
                });
            });
        if !open {
            self.silence(&mut out);
        }
        self.open = open;
        out
    }
}
