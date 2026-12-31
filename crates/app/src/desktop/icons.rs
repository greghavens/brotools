//! Original monochrome artwork from assets/. Uploaded once per context and tinted by the theme.
use eframe::egui::{self, TextureHandle, load::SizedTexture};

macro_rules! marks {
    ($($name:literal),* $(,)?) => {
        /// Toolbar symbols, drawn at four times their size.
        pub(super) const MARKS: &[(&str, &[u8])] = &[$(
            ($name, include_bytes!(concat!("../../../../assets/toolbar/", $name, ".png"))),
        )*];
    };
}
marks![
    "automation-follows-edit",
    "clip-gain",
    "clock-small",
    "conductor",
    "count-off",
    "disclose-closed",
    "disclose-open",
    "dropdown",
    "dropdown-small",
    "elastic",
    "fast-forward",
    "freeze",
    "go-to-end",
    "hide-dot",
    "hide-lists",
    "input-monitor",
    "input-quantize",
    "insertion-follows-playback",
    "keyboard-focus",
    "layered-editing",
    "link-timeline-edit",
    "link-track-edit",
    "markers-follow-edit",
    "menu-round",
    "metronome",
    "midi-merge",
    "mirrored-midi",
    "note-duration-follows-clip",
    "note-eighth",
    "note-eighth-triplet",
    "note-half",
    "note-pitch",
    "note-quarter",
    "note-sixteenth",
    "note-sixtyfourth",
    "note-thirtysecond",
    "note-whole",
    "online",
    "open-mix-window",
    "pan-inverse",
    "pan-link",
    "play",
    "play-loop",
    "playlists-follow-edit",
    "plugin-target",
    "record",
    "record-destructive",
    "quantize",
    "quantize-settings",
    "record-enable",
    "record-loop",
    "record-quickpunch",
    "return-to-zero",
    "rewind",
    "ruler-add",
    "ruler-marker",
    "ruler-song-start",
    "show-dot",
    "show-editor",
    "show-lists",
    "status-freeze",
    "status-input-monitor",
    "status-mute",
    "status-record-enabled",
    "status-session-online",
    "status-solo",
    "status-task",
    "status-timeline-online",
    "stop",
    "tab-to-transient",
    "timebase-samples",
    "timebase-ticks",
    "tool-grabber",
    "tool-grabber-separation",
    "tool-pencil",
    "tool-pencil-line",
    "tool-scrubber",
    "tool-selector",
    "tool-trim",
    "tool-trim-loop",
    "tool-trim-tce",
    "tool-zoom",
    "track-audio",
    "track-aux",
    "track-folder",
    "track-instrument",
    "track-master",
    "track-midi",
    "track-routing-folder",
    "track-vca",
    "track-video",
    "velocity-off",
    "velocity-on",
    "view-selector",
    "wait-for-note",
    "zoom-audio",
    "zoom-h-in",
    "zoom-h-out",
    "zoom-in-h",
    "zoom-midi",
    "zoom-out-h",
    "zoom-toggle",
    "zoom-v-in",
    "zoom-v-out",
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

pub(super) fn window() -> Option<egui::IconData> {
    eframe::icon_data::from_png_bytes(include_bytes!("../../../../assets/brand/brotools-256.png"))
        .ok()
}

fn load(ctx: &egui::Context, name: &'static str, bytes: &[u8]) -> Option<TextureHandle> {
    let id = egui::Id::new(("brotools-icon", name, bytes.len()));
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

/// The symbol of exactly this note value. Part 4 is a quarter, and a bar (zero)
/// is shown as a whole note.
pub(super) const fn note(part: u32, dotted: bool, triplet: bool) -> Option<&'static str> {
    Some(match (part, dotted, triplet) {
        (0 | 1, false, false) => "note-whole",
        (2, false, false) => "note-half",
        (4, false, false) => "note-quarter",
        (8, false, false) => "note-eighth",
        (8, false, true) => "note-eighth-triplet",
        (16, false, false) => "note-sixteenth",
        (32, false, false) => "note-thirtysecond",
        (64, false, false) => "note-sixtyfourth",
        _ => return None,
    })
}
/// The same next to its name: without a symbol of its own, that of the plain note.
pub(super) const fn note_beside(part: u32, dotted: bool, triplet: bool) -> Option<&'static str> {
    match note(part, dotted, triplet) {
        None => note(part, false, false),
        own => own,
    }
}

/// Paints a toolbar symbol in the middle of a place, shrunk if it must be.
pub(super) fn mark(ui: &egui::Ui, at: egui::Rect, name: &'static str, tint: egui::Color32) {
    ui.painter().extend(mark_shape(ui.ctx(), at, name, tint));
}
pub(super) fn mark_shape(
    ctx: &egui::Context,
    at: egui::Rect,
    name: &'static str,
    tint: egui::Color32,
) -> Option<egui::Shape> {
    let (_, bytes) = MARKS.iter().find(|(key, _)| *key == name)?;
    // Some names exist in both sets of artwork.
    let id = egui::Id::new(("brotools-mark", name));
    let ready = ctx.data(|d| d.get_temp::<TextureHandle>(id));
    let art = ready.or_else(|| {
        let art = load(ctx, name, bytes)?;
        ctx.data_mut(|d| d.insert_temp(id, art.clone()));
        Some(art)
    })?;
    let size = art.size_vec2() / 4.;
    let scale = (at.width() / size.x).min(at.height() / size.y).min(1.);
    let place = egui::Rect::from_center_size(at.center(), size * scale);
    let uv = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1., 1.));
    Some(egui::Shape::image(art.id(), place, uv, tint))
}

#[cfg(test)]
mod tests {
    use super::{super::roll::Value, *};
    #[test]
    fn every_embedded_icon_decodes_as_white_artwork() {
        for (name, bytes) in MARKS {
            let art = eframe::icon_data::from_png_bytes(bytes).unwrap();
            assert_eq!((art.width % 4, art.height % 4), (0, 0), "{name}");
            assert!(art.rgba.chunks(4).any(|p| p[3] == 255), "{name} is empty");
            let white = |p: &[u8]| p[3] == 0 || p[..3] == [255; 3];
            assert!(art.rgba.chunks(4).all(white), "{name} carries colour");
        }
        assert!(window().is_some());
    }
    #[test]
    fn every_place_takes_the_symbol_of_a_note_value_from_one_function() {
        let plain = [
            (0, "note-whole"),
            (1, "note-whole"),
            (2, "note-half"),
            (4, "note-quarter"),
            (8, "note-eighth"),
            (16, "note-sixteenth"),
            (32, "note-thirtysecond"),
            (64, "note-sixtyfourth"),
        ];
        for (part, name) in plain {
            assert!(MARKS.iter().any(|(key, _)| *key == name), "{name}");
            assert_eq!(note(part, false, false), Some(name));
            // Nothing says dotted without words, and only one says triplet.
            let triplet = (part == 8).then_some("note-eighth-triplet");
            assert_eq!(note(part, true, false), None);
            assert_eq!(note(part, false, true), triplet);
            assert_eq!(note_beside(part, true, false), Some(name));
            assert_eq!(note_beside(part, false, true), triplet.or(Some(name)));
        }
        assert_eq!(note_beside(3, false, false), None);
        // The grid of the MIDI Editor, with each value of its menu.
        for (part, _) in Value::PARTS {
            for (dotted, triplet) in [(false, false), (true, false), (false, true)] {
                let grid = Value {
                    part,
                    dotted,
                    triplet,
                };
                assert_eq!(grid.art(), note_beside(part.into(), dotted, triplet));
                assert!(grid.art().is_some());
            }
        }
        // The Nudge value, which has its name next to it as well.
        use super::super::nudge::{Feel, Value as Nudge};
        for (part, feel, name) in [
            (4, Feel::Straight, "note-quarter"),
            (4, Feel::Dotted, "note-quarter"),
            (8, Feel::Triplet, "note-eighth-triplet"),
            (16, Feel::Triplet, "note-sixteenth"),
            (64, Feel::Dotted, "note-sixtyfourth"),
        ] {
            assert_eq!(Nudge::Note(part, feel).art(), Some(name));
        }
        assert_eq!(Nudge::Bars(1).art(), None);
    }
}
