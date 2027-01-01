//! The step sequencer in the window of the drum machine: sixteen steps for each of
//! its pads, in sixteen patterns.
use super::*;
use brotools_engine::plugins::{Insert, PATTERNS, STEPS, Sequence, spec};
use skin::*;
use window::plate;

/// The bar that is always there, and the steps below it.
pub(super) const BAR_HIGH: f32 = 26.;
const ROW: f32 = 19.;
pub(super) const HIGH: f32 = 16. * ROW + 24.;
pub(super) const WIDE: f32 = 460.;
/// How hard a step is struck, by the clicks on it.
const LEVELS: [u8; 4] = [0, 127, 90, 50];

/// What a window shows of it.
#[derive(Clone, Copy, Default)]
pub(super) struct Shown {
    /// The steps, in place of the pads.
    pub steps: bool,
    pattern: u8,
}
/// The choice between pads and steps. Returns the patterns after a click.
pub(super) fn bar(ui: &mut egui::Ui, insert: &Insert, shown: &mut Shown) -> Option<Sequence> {
    let size = vec2(ui.available_width(), BAR_HIGH);
    let (all, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    ui.painter().rect_filled(all, 0., SHADE);
    let at = |x: f32, wide: f32| Rect::from_min_size(all.min + vec2(x, 4.), vec2(wide, 18.));
    for (x, word, steps) in [(8., "Pads", false), (72., "Steps", true)] {
        let face = Key::new(word, word).lit(shown.steps == steps, PICKED);
        if plate(ui, at(x, 60.), face.enabled(ui.is_enabled()), word).clicked() {
            shown.steps = steps;
        }
    }
    let own = insert.sequence.as_deref().cloned().unwrap_or_default();
    let first = brotools_engine::key_name(60, false);
    let help = format!("Keys from {first} up play the patterns for as long as they are held");
    let face = Key::new("Sequencer", &help).lit(own.on, PICKED);
    if plate(
        ui,
        at(150., 80.),
        face.enabled(ui.is_enabled()),
        "Sequencer",
    )
    .clicked()
    {
        return Some(Sequence { on: !own.on, ..own });
    }
    if shown.steps {
        let mut swing = own.swing;
        let control = egui::DragValue::new(&mut swing)
            .range(0..=100)
            .prefix("Swing ")
            .suffix("%");
        if ui.put(at(338., 110.), control).changed() {
            return Some(Sequence { swing, ..own });
        }
        let press = tracks::field(ui, at(240., 90.), "Pattern", &name(shown.pattern), true);
        window::choices(&press, |ui| {
            for n in 0..PATTERNS {
                let used = own.patterns.contains_key(&n);
                let word = egui::RichText::new(name(n));
                let word = if used { word.strong() } else { word };
                if ui.selectable_label(n == shown.pattern, word).clicked() {
                    shown.pattern = n;
                }
            }
        });
    }
    None
}
fn name(pattern: u8) -> String {
    let key = brotools_engine::key_name(60 + pattern, false);
    format!("{} · {key}", pattern + 1)
}
/// The steps of the pattern that is shown. Returns the patterns after a click.
pub(super) fn grid(ui: &mut egui::Ui, insert: &Insert, shown: Shown) -> Option<Sequence> {
    let size = vec2(WIDE.max(ui.available_width()), HIGH);
    let (all, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    ui.painter().rect_filled(all, 0., BAR);
    let own = insert.sequence.as_deref().cloned().unwrap_or_default();
    let mut next = None;
    let pads = spec(&insert.plugin).map_or(&[][..], |s| s.params);
    for pad in 0..16u8 {
        let top = all.top() + 6. + f32::from(pad) * ROW;
        let id = format!("pad_{}", pad + 1);
        let sound = pads.iter().find(|p| p.id == id);
        let sound = sound.and_then(|p| p.choices.get(insert.value(p) as usize));
        let sound = sound.copied().unwrap_or("Empty");
        let place = Rect::from_min_size(pos2(all.left() + 8., top), vec2(90., ROW - 3.));
        tracks::fitted(ui, place, 10., LABEL, &format!("{} {sound}", pad + 1));
        for step in 0..STEPS {
            // Beats stand a little apart.
            let x = 104. + 21. * step as f32 + 4. * (step / 4) as f32;
            let place = pos2(all.left() + x, top);
            let place = Rect::from_min_size(place, vec2(19., ROW - 3.));
            let level = own.level(shown.pattern, pad, step);
            let id = format!("Pad {} step {}", pad + 1, step + 1);
            // The harder a step, the brighter it is.
            let part = 0.45 + 0.75 * f32::from(level) / 127.;
            let [r, g, b, _] = PICKED.to_array().map(|v| (f32::from(v) * part) as u8);
            let color = C::from_rgb(r, g, b);
            let face = Key::new(
                &id,
                "Click for a step, and again for a softer one. Alt-click takes it out.",
            );
            let face = face.lit(level > 0, color).enabled(ui.is_enabled());
            let press = key(ui, place, face);
            if press.clicked() {
                let at = LEVELS.iter().position(|l| *l == level).unwrap_or(0);
                let level = match window::click_keys(&press).alt {
                    true => 0,
                    false => LEVELS[(at + 1) % LEVELS.len()],
                };
                let mut new = own.clone();
                new.set(shown.pattern, pad, step, level);
                next = Some(new);
            }
        }
    }
    next
}
