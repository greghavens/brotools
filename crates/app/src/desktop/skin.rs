//! Colours, type sizes and the painted parts every window shares.
use super::*;

pub(super) const WINDOW: C = C::from_rgb(25, 25, 25);
pub(super) const BAR: C = C::from_rgb(49, 49, 49);
pub(super) const FACE: C = C::from_rgb(75, 75, 75);
pub(super) const FACE_OVER: C = C::from_rgb(95, 95, 95);
/// The slightly darker ground behind a group of controls.
pub(super) const SHADE: C = C::from_rgb(41, 41, 41);
pub(super) const EDGE: C = C::from_rgb(28, 28, 28);
pub(super) const RIM: C = C::from_rgb(96, 96, 96);
pub(super) const WELL: C = C::BLACK;
pub(super) const LABEL: C = C::from_rgb(177, 177, 177);
pub(super) const HEAD: C = C::from_rgb(190, 190, 190);
pub(super) const NUMBER: C = C::from_rgb(56, 209, 119);
pub(super) const NUMBER_DIM: C = C::from_rgb(30, 119, 67);
pub(super) const PICKED: C = C::from_rgb(30, 110, 153);
pub(super) const LIST: C = C::from_rgb(57, 57, 57);
/// A bypassed effect.
pub(super) const ORANGE: C = C::from_rgb(206, 116, 32);
pub(super) const RED: C = C::from_rgb(254, 51, 51);
/// Trim mode.
pub(super) const YELLOW: C = C::from_rgb(232, 196, 60);
/// A send that is muted.
pub(super) const BLUE: C = C::from_rgb(38, 92, 158);

/// How a button reads: what it does, whether it is lit, and in which colour.
#[derive(Clone, Copy)]
pub(super) struct Key<'a> {
    pub name: &'a str,
    pub help: &'a str,
    pub lit: Option<C>,
    pub enabled: bool,
}
impl<'a> Key<'a> {
    pub fn new(name: &'a str, help: &'a str) -> Self {
        Self {
            name,
            help,
            lit: None,
            enabled: true,
        }
    }
    pub fn lit(mut self, on: bool, color: C) -> Self {
        self.lit = on.then_some(color);
        self
    }
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
}

// WidgetInfo storage in egui is debug-only. Capture the same labels for
// simulated pointer events without enabling the debug overlay in test builds.
#[cfg(test)]
type Labels = std::collections::HashMap<egui::Id, String>;

#[cfg(test)]
fn label_key(ctx: &egui::Context) -> egui::Id {
    egui::Id::new(("test widget labels", ctx.viewport_id()))
}

#[cfg(test)]
pub(super) fn labels(ctx: &egui::Context) -> Labels {
    let key = label_key(ctx);
    let pass = ctx.cumulative_pass_nr();
    ctx.data(|d| d.get_temp::<(u64, Labels)>(key))
        .filter(|(n, _)| n.checked_add(1) == Some(pass))
        .map(|(_, labels)| labels)
        .unwrap_or_default()
}

pub(super) fn describe(response: &egui::Response, make: impl Fn() -> egui::WidgetInfo) {
    #[cfg(test)]
    if let Some(label) = make().label {
        let ctx = &response.ctx;
        let key = label_key(ctx);
        let pass = ctx.cumulative_pass_nr();
        ctx.data_mut(|d| {
            let (n, labels) = d.get_temp_mut_or_default::<(u64, Labels)>(key);
            if *n != pass {
                labels.clear();
                *n = pass;
            }
            labels.insert(response.id, label);
        });
    }
    response.widget_info(make);
}

/// A button face at an exact place. The caller draws the symbol on it.
pub(super) fn key(ui: &mut egui::Ui, at: Rect, key: Key<'_>) -> egui::Response {
    let sense = match key.enabled {
        true => egui::Sense::click(),
        false => egui::Sense::hover(),
    };
    let touch = ui.interact(at, ui.id().with(key.name), sense);
    describe(&touch, || {
        egui::WidgetInfo::selected(
            egui::WidgetType::Button,
            key.enabled,
            key.lit.is_some(),
            key.name,
        )
    });
    let over = key.enabled && touch.hovered();
    let face = match key.lit {
        Some(color) => color,
        None if touch.is_pointer_button_down_on() => EDGE,
        None if over => FACE_OVER,
        None => FACE,
    };
    let p = ui.painter();
    p.rect_filled(at, 2., face);
    p.hline(
        at.x_range().shrink(2.),
        at.top() + 0.5,
        Stroke::new(1_f32, RIM),
    );
    p.rect_stroke(at, 2., Stroke::new(1_f32, EDGE), egui::StrokeKind::Outside);
    if key.help.is_empty() {
        touch
    } else {
        touch.on_hover_text(key.help)
    }
}
/// The black display that holds counters and values.
pub(super) fn well(ui: &egui::Ui, at: Rect) {
    ui.painter().rect_filled(at, 3., WELL);
    ui.painter().rect_stroke(
        at,
        3.,
        Stroke::new(1_f32, C::from_rgb(81, 81, 81)),
        egui::StrokeKind::Outside,
    );
}
/// The line between two groups of controls.
pub(super) fn divider(ui: &egui::Ui, x: f32, y: std::ops::RangeInclusive<f32>) {
    let p = ui.painter();
    p.vline(x, y.clone(), Stroke::new(1_f32, EDGE));
    p.vline(x + 1., y, Stroke::new(1_f32, RIM.gamma_multiply(0.5)));
}
pub(super) fn text(ui: &egui::Ui, at: egui::Pos2, align: Align2, size: f32, color: C, s: &str) {
    let font = FontId::proportional(size);
    ui.painter().text(at, align, s, font, color);
}

/// A round button of several, of which one is chosen. A button can have no rim of
/// its own, so that is drawn for this alone.
#[must_use]
pub(super) struct Radio<'a>(egui::RadioButton<'a>);
impl<'a> Radio<'a> {
    pub fn new(on: bool, name: impl egui::IntoAtoms<'a>) -> Self {
        Self(egui::RadioButton::new(on, name))
    }
}
impl egui::Widget for Radio<'_> {
    fn ui(self, ui: &mut egui::Ui) -> egui::Response {
        let own = ui.style().clone();
        let seen = &mut ui.visuals_mut().widgets;
        for (state, rim) in [
            (&mut seen.inactive, LABEL),
            (&mut seen.hovered, C::WHITE),
            (&mut seen.active, C::WHITE),
        ] {
            (state.bg_fill, state.bg_stroke) = (WELL, Stroke::new(1_f32, rim));
        }
        let press = ui.add(self.0);
        ui.set_style(own);
        press
    }
}
pub(super) fn radio<'a>(
    ui: &mut egui::Ui,
    on: bool,
    name: impl egui::IntoAtoms<'a>,
) -> egui::Response {
    ui.add(Radio::new(on, name))
}
pub(super) fn radio_value<'a, T: PartialEq>(
    ui: &mut egui::Ui,
    now: &mut T,
    own: T,
    name: impl egui::IntoAtoms<'a>,
) -> egui::Response {
    let mut press = radio(ui, *now == own, name);
    if press.clicked() && *now != own {
        *now = own;
        press.mark_changed();
    }
    press
}
/// The look of every menu, list and dialog.
pub(super) fn dress(style: &mut egui::Style) {
    use egui::{CornerRadius, FontFamily, TextStyle};
    let v = &mut style.visuals;
    *v = egui::Visuals::dark();
    v.panel_fill = BAR;
    v.window_fill = BAR;
    v.extreme_bg_color = WELL;
    v.window_corner_radius = CornerRadius::same(4);
    v.menu_corner_radius = CornerRadius::same(3);
    v.selection.bg_fill = PICKED;
    v.selection.stroke = Stroke::new(1_f32, C::WHITE);
    v.widgets.noninteractive.bg_stroke = Stroke::new(1_f32, EDGE);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1_f32, HEAD);
    for (w, face) in [
        (&mut v.widgets.inactive, FACE),
        (&mut v.widgets.hovered, FACE_OVER),
        (&mut v.widgets.active, PICKED),
        (&mut v.widgets.open, PICKED),
    ] {
        w.bg_fill = face;
        w.weak_bg_fill = face;
        w.bg_stroke = Stroke::NONE;
        w.fg_stroke = Stroke::new(1_f32, C::from_gray(225));
        w.corner_radius = CornerRadius::same(2);
        w.expansion = 0.;
    }
    for (kind, size) in [
        (TextStyle::Small, 10.),
        (TextStyle::Body, 12.),
        (TextStyle::Button, 12.),
        (TextStyle::Heading, 15.),
    ] {
        let font = FontId::new(size, FontFamily::Proportional);
        style.text_styles.insert(kind, font);
    }
    let mono = FontId::new(12., FontFamily::Monospace);
    style.text_styles.insert(TextStyle::Monospace, mono);
    style.spacing.button_padding = vec2(8., 3.);
    style.spacing.item_spacing = vec2(6., 4.);
}
