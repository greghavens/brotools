//! Original monochrome artwork from assets/. Uploaded once per context and tinted by the theme.
use eframe::egui::{self, Button, Image, IntoAtoms, TextureHandle, Vec2, load::SizedTexture};

macro_rules! artwork {
    ($($name:literal),* $(,)?) => {
        const ART: &[(&str, &[u8])] = &[$(
            ($name, include_bytes!(concat!("../../../../assets/png/", $name, ".png"))),
        )*];
    };
}
artwork![
    "audio-io", "bounce", "import", "marker", "open", "pause", "play", "record", "redo", "routing",
    "save", "save-as", "split", "stop", "undo", "waveform",
];
macro_rules! panels {
    ($($name:literal),* $(,)?) => {
        const PANELS: &[(&str, &[u8])] = &[$(
            ($name, include_bytes!(concat!("../../../../assets/plugins/", $name, ".png"))),
        )*];
    };
}
panels![
    "delay",
    "dynamics",
    "eq",
    "harmonic",
    "instruments",
    "modulation",
    "pitch",
    "restoration",
    "reverb",
    "spatial",
    "utility",
];
pub(super) fn panel_bytes(name: &str) -> Option<&'static [u8]> {
    Some(PANELS.iter().find(|(key, _)| *key == name)?.1)
}
/// Artwork above a plug-in's controls.
pub(super) fn panel(ctx: &egui::Context, name: &'static str) -> Option<SizedTexture> {
    load(ctx, name, panel_bytes(name)?).map(|t| SizedTexture::from_handle(&t))
}
const SIZE: f32 = 16.;

pub(super) fn window() -> Option<egui::IconData> {
    eframe::icon_data::from_png_bytes(include_bytes!("../../../../assets/brand/brotools-256.png"))
        .ok()
}

fn texture(ctx: &egui::Context, name: &'static str) -> Option<TextureHandle> {
    load(ctx, name, ART.iter().find(|(key, _)| *key == name)?.1)
}
fn load(ctx: &egui::Context, name: &'static str, bytes: &[u8]) -> Option<TextureHandle> {
    let id = egui::Id::new(("brotools-icon", name));
    if let Some(ready) = ctx.data(|d| d.get_temp::<TextureHandle>(id)) {
        return Some(ready);
    }
    let art = eframe::icon_data::from_png_bytes(bytes).ok()?;
    let image = egui::ColorImage::from_rgba_unmultiplied(
        [art.width as usize, art.height as usize],
        &art.rgba,
    );
    let handle = ctx.load_texture(name, image, egui::TextureOptions::LINEAR);
    ctx.data_mut(|d| d.insert_temp(id, handle.clone()));
    Some(handle)
}

/// Icon beside a text label. The label stays for accessibility and automation.
pub(super) fn button<'a>(
    ui: &egui::Ui,
    name: &'static str,
    label: impl IntoAtoms<'a>,
    tint: Option<egui::Color32>,
) -> Button<'a> {
    // Narrow windows keep every labelled control on screen instead.
    let roomy = ui.ctx().content_rect().width() >= 1100.;
    match roomy.then(|| texture(ui.ctx(), name)).flatten() {
        Some(art) => {
            let color = tint.unwrap_or(ui.visuals().widgets.inactive.fg_stroke.color);
            let image = Image::new(SizedTexture::from_handle(&art))
                .fit_to_exact_size(Vec2::splat(SIZE))
                .tint(color);
            Button::new((image, label))
        }
        None => Button::new(label),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_embedded_icon_decodes_as_white_artwork() {
        for (name, bytes) in ART {
            let art = eframe::icon_data::from_png_bytes(bytes).unwrap();
            assert_eq!((art.width, art.height), (64, 64), "{name}");
            assert!(art.rgba.chunks(4).any(|p| p[3] == 255), "{name} is empty");
            assert!(
                art.rgba.chunks(4).all(|p| p[3] == 0 || p[..3] == [255; 3]),
                "{name} carries colour"
            );
        }
        assert!(window().is_some());
    }
}
