//! The preferences that are one choice each: what they are, where the file has
//! them, and their places in the window.
use super::*;
use brotools_engine::{
    ClipCoding, Coding, FadeShape, MiddleC, Quality, Send as BusSend, Thin, Track, TrackCoding,
};
use serde_json::Value;
use skin::*;

/// How long a light of a meter stays on.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum Lights {
    Seconds,
    #[default]
    Infinite,
    Never,
}
impl Lights {
    const ALL: [(Self, &str); 3] = [
        (Self::Seconds, "3 Seconds"),
        (Self::Infinite, "Infinite"),
        (Self::Never, "None"),
    ];
    pub fn time(self) -> Option<Duration> {
        match self {
            Self::Seconds => Some(Duration::from_secs(3)),
            Self::Infinite => None,
            Self::Never => Some(Duration::ZERO),
        }
    }
}
/// What the recordings that are held can take together.
const CACHES: [(u64, &str); 6] = [
    (0, "None"),
    (256, "256 MB"),
    (1024, "1 GB"),
    (4096, "4 GB"),
    (16_384, "16 GB"),
    (65_536, "64 GB"),
];
pub(super) const SHAPES: [(FadeShape, &str); 5] = [
    (FadeShape::Linear, "Linear"),
    (FadeShape::EqualPower, "Equal Power"),
    (FadeShape::SCurve, "S-Curve"),
    (FadeShape::Fast, "Fast"),
    (FadeShape::Slow, "Slow"),
];
const MIDDLES: [(MiddleC, &str); 4] = [
    (MiddleC::C3, "C3"),
    (MiddleC::C4, "C4"),
    (MiddleC::C5, "C5"),
    (MiddleC::Number, "MIDI Note Number 60"),
];
/// How much is left out of automation.
const THINS: [(Option<Thin>, &str); 5] = [
    (None, "None"),
    (Some(Thin::Little), "Little"),
    (Some(Thin::Some), "Some"),
    (Some(Thin::More), "More"),
    (Some(Thin::Most), "Most"),
];
const TRACKS: [(TrackCoding, &str); 4] = [
    (TrackCoding::None, "None"),
    (TrackCoding::Tracks, "Tracks"),
    (TrackCoding::Groups, "Groups"),
    (TrackCoding::Kind, "Track Type"),
];
const CLIPS: [(ClipCoding, &str); 4] = [
    (ClipCoding::None, "None"),
    (ClipCoding::Tracks, "Tracks"),
    (ClipCoding::Groups, "Groups"),
    (ClipCoding::Track, "Track Color"),
];
/// Milliseconds that a hand or the way back from it can take.
const SLOWEST: u16 = 10_000;
const MOST_BACKUPS: u16 = 999;
const MOST_GAIN: u8 = 60;
const MOST_OFFSET: i16 = 10_000;
const FADES: [&str; 3] = ["Fade In", "Fade Out", "Crossfade"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Coalesce {
    Pass,
    Exit,
    Manual,
}
impl Coalesce {
    pub const ALL: [(Self, &'static str); 3] = [
        (Self::Pass, "After Every Pass"),
        (Self::Exit, "On Exiting Trim Mode"),
        (Self::Manual, "Manually"),
    ];
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Usual {
    pub coalesce: Coalesce,
    pub compensate_keys: bool,
    pub direct_style: bool,
    pub compensate_inputs: bool,
    pub tips: bool,
    /// More than one track can be armed.
    pub latch: bool,
    pub undo: u8,
    /// Of a new fade-in, fade-out and crossfade.
    pub fades: [FadeShape; 3],
    /// Milliseconds of the crossfade beside each end of a punch.
    pub punch: u8,
    pub quiet_sends: bool,
    pub follow_pan: bool,
    pub lights: Lights,
    pub f11: bool,
    /// Megabytes for recordings that are held in memory.
    pub cache: u64,
    /// The insertion goes to where scrubbing stops.
    pub scrubs: bool,
    /// How long the peak beside a fader stays.
    pub peaks: Lights,
    pub middle_c: MiddleC,
    /// Samples that notes play later than they are written.
    pub midi_offset: i16,
    /// Milliseconds after which a control that does not feel hands is let go.
    pub touch: u16,
    /// Milliseconds on the way back to earlier automation.
    pub auto_match: u16,
    /// What a pass has written is evened out and thinned.
    pub smooths: bool,
    pub thin: Option<Thin>,
    /// The backups of a session that stay when it is saved. Zero is for all.
    pub backups: u16,
    /// Tenths of a decibel that a nudge changes clip gain by.
    pub gain_step: u8,
    /// Number keys 1 to 5 recall Clip Effects instead of zoom.
    pub effects_keys: bool,
    /// Files that are dragged into a session are copied to it.
    pub copies: bool,
    /// Of files at another sample rate that are dragged into a session.
    pub quality: Quality,
    pub tce_shift: bool,
    pub tce_mode: brotools_engine::Elastic,
}
impl Default for Usual {
    fn default() -> Self {
        Self {
            coalesce: Coalesce::Pass,
            compensate_keys: true,
            direct_style: false,
            compensate_inputs: true,
            tips: true,
            latch: true,
            undo: 128,
            fades: [FadeShape::Linear, FadeShape::Linear, FadeShape::EqualPower],
            punch: 10,
            quiet_sends: true,
            follow_pan: true,
            lights: Lights::default(),
            f11: true,
            cache: 1024,
            scrubs: true,
            peaks: Lights::default(),
            middle_c: MiddleC::default(),
            midi_offset: 0,
            touch: 600,
            auto_match: 250,
            smooths: false,
            thin: Some(Thin::default()),
            backups: 0,
            gain_step: 5,
            effects_keys: false,
            copies: false,
            quality: Quality::default(),
            tce_shift: false,
            tce_mode: Default::default(),
        }
    }
}
fn named<T: Copy + PartialEq>(all: &[(T, &'static str)], own: T) -> &'static str {
    all.iter().find(|a| a.0 == own).map_or("", |a| a.1)
}
fn known<T: Copy>(all: &[(T, &str)], value: &Value, own: T) -> T {
    all.iter().find(|a| *value == a.1).map_or(own, |a| a.0)
}
/// A field that opens these choices.
fn choose<T: Copy + PartialEq>(
    ui: &mut egui::Ui,
    place: Rect,
    id: &str,
    all: &[(T, &'static str)],
    own: &mut T,
) {
    let press = tracks::field(ui, place, id, named(all, *own), true);
    window::choices(&press, |ui| {
        for &(one, word) in all {
            ui.selectable_value(own, one, word);
        }
    });
}
/// Its part of the Display page. The session keeps this, so there has to be one.
pub(super) fn coding(ui: &mut egui::Ui, all: Rect, own: &mut Option<Coding>) {
    let at =
        |top: f32, left: f32, w: f32| Rect::from_min_size(all.min + vec2(left, top), vec2(w, 18.));
    let head = at(100., 14., 300.).left_center();
    let word = "Default Track and Clip Color Coding";
    text(ui, head, Align2::LEFT_CENTER, 11., HEAD, word);
    let on = own.is_some();
    let mut shown = own.unwrap_or_default();
    ui.add_enabled_ui(on, |ui| {
        for (top, word) in [(126., "Tracks:"), (150., "Clips:")] {
            let place = at(top, 14., 90.).right_center();
            text(ui, place, Align2::RIGHT_CENTER, 10., LABEL, word);
        }
        let place = at(126., 112., 130.);
        choose(ui, place, "Track Color Coding", &TRACKS, &mut shown.tracks);
        let place = at(150., 112., 130.);
        choose(ui, place, "Clip Color Coding", &CLIPS, &mut shown.clips);
    });
    let word = match on {
        true => "Saved with the session. Colors from the Color Palette stay.",
        false => "Saved with the session. Open one first.",
    };
    let place = at(174., 14., 530.).left_center();
    text(ui, place, Align2::LEFT_CENTER, 10., LABEL, word);
    *own = on.then_some(shown);
}
const TCE_PLUGINS: [(bool, &str); 2] = [(false, "Elastic Audio"), (true, "Time Shift")];
impl Usual {
    /// The page and the name of each setting in the file.
    pub fn written(&self) -> [(&'static str, &'static str, Value); 31] {
        let shape = |n: usize| named(&SHAPES, self.fades[n]).into();
        let lights = named(&Lights::ALL, self.lights).into();
        [
            ("display", "show_tool_tips", self.tips.into()),
            (
                "operation",
                "latch_record_enable_buttons",
                self.latch.into(),
            ),
            ("operation", "pec_direct_style", self.direct_style.into()),
            ("editing", "levels_of_undo", self.undo.into()),
            (
                "editing",
                "number_keys_recall_clip_effects",
                self.effects_keys.into(),
            ),
            ("editing", "default_fade_in", shape(0)),
            ("editing", "default_fade_out", shape(1)),
            ("editing", "default_crossfade", shape(2)),
            ("editing", "punch_crossfade_ms", self.punch.into()),
            (
                "mixing",
                "coalesce_trim",
                named(&Coalesce::ALL, self.coalesce).into(),
            ),
            (
                "mixing",
                "compensate_side_chains",
                self.compensate_keys.into(),
            ),
            (
                "mixing",
                "compensate_hw_inputs",
                self.compensate_inputs.into(),
            ),
            ("mixing", "sends_default_to_inf", self.quiet_sends.into()),
            (
                "mixing",
                "send_pans_follow_main_pan",
                self.follow_pan.into(),
            ),
            ("metering", "clip_indication", lights),
            ("midi", "f11_for_wait_for_note", self.f11.into()),
            ("operation", "disk_cache_mb", self.cache.into()),
            (
                "operation",
                "edit_insertion_follows_scrub_shuttle",
                self.scrubs.into(),
            ),
            (
                "metering",
                "peak_hold",
                named(&Lights::ALL, self.peaks).into(),
            ),
            ("midi", "middle_c", named(&MIDDLES, self.middle_c).into()),
            (
                "midi",
                "global_playback_offset_samples",
                self.midi_offset.into(),
            ),
            ("mixing", "touch_timeout_ms", self.touch.into()),
            ("mixing", "automatch_time_ms", self.auto_match.into()),
            (
                "mixing",
                "smooth_and_thin_data_after_pass",
                self.smooths.into(),
            ),
            (
                "mixing",
                "degree_of_thinning",
                named(&THINS, self.thin).into(),
            ),
            ("operation", "most_recent_backups", self.backups.into()),
            (
                "editing",
                "clip_gain_nudge_db",
                (f64::from(self.gain_step) / 10.).into(),
            ),
            (
                "processing",
                "automatically_copy_files_on_import",
                self.copies.into(),
            ),
            (
                "processing",
                "sample_rate_conversion_quality",
                named(&Quality::ALL, self.quality).into(),
            ),
            (
                "processing",
                "tce_plugin",
                named(&TCE_PLUGINS, self.tce_shift).into(),
            ),
            (
                "processing",
                "tce_mode",
                named(&brotools_engine::Elastic::ALL, self.tce_mode).into(),
            ),
        ]
    }
    /// What cannot be read stays as it is.
    pub fn read(&mut self, saved: &Value) {
        let [
            tips,
            latch,
            direct,
            undo,
            effects_keys,
            first,
            last,
            cross,
            punch,
            coalesce,
            keys,
            inputs,
            quiet,
            pan,
            lights,
            f11,
            cache,
            scrubs,
            peaks,
            middle_c,
            midi_offset,
            touch,
            auto_match,
            smooths,
            thin,
            backups,
            gain_step,
            copies,
            quality,
            tce_shift,
            tce_mode,
        ] = self.written().map(|(page, name, _)| &saved[page][name]);
        self.coalesce = known(&Coalesce::ALL, coalesce, self.coalesce);
        for (own, value) in [
            (&mut self.tips, tips),
            (&mut self.effects_keys, effects_keys),
            (&mut self.latch, latch),
            (&mut self.direct_style, direct),
            (&mut self.compensate_keys, keys),
            (&mut self.compensate_inputs, inputs),
            (&mut self.quiet_sends, quiet),
            (&mut self.follow_pan, pan),
            (&mut self.f11, f11),
            (&mut self.scrubs, scrubs),
            (&mut self.smooths, smooths),
            (&mut self.copies, copies),
        ] {
            *own = value.as_bool().unwrap_or(*own);
        }
        let size = CACHES.iter().find(|c| *cache == c.0);
        self.cache = size.map_or(self.cache, |c| c.0);
        let number = |value: &Value| value.as_u64().and_then(|n| u8::try_from(n).ok());
        self.undo = number(undo).map_or(self.undo, |n| n.clamp(1, 128));
        self.punch = number(punch).map_or(self.punch, |n| n.min(50));
        for (own, value) in self.fades.iter_mut().zip([first, last, cross]) {
            *own = SHAPES.iter().find(|s| *value == s.1).map_or(*own, |s| s.0);
        }
        self.lights = known(&Lights::ALL, lights, self.lights);
        self.peaks = known(&Lights::ALL, peaks, self.peaks);
        self.middle_c = known(&MIDDLES, middle_c, self.middle_c);
        self.quality = known(&Quality::ALL, quality, self.quality);
        self.tce_shift = known(&TCE_PLUGINS, tce_shift, self.tce_shift);
        self.tce_mode = known(&brotools_engine::Elastic::ALL, tce_mode, self.tce_mode);
        self.thin = known(&THINS, thin, self.thin);
        let tenths = gain_step.as_f64().map(|db| (db * 10.).round());
        let tenths = tenths.map(|n| n.clamp(1., MOST_GAIN.into()) as u8);
        self.gain_step = tenths.unwrap_or(self.gain_step);
        let offset = midi_offset.as_i64().and_then(|n| i16::try_from(n).ok());
        let offset = offset.map(|n| n.clamp(-MOST_OFFSET, MOST_OFFSET));
        self.midi_offset = offset.unwrap_or(self.midi_offset);
        for (own, value, most) in [
            (&mut self.touch, touch, SLOWEST),
            (&mut self.auto_match, auto_match, SLOWEST),
            (&mut self.backups, backups, MOST_BACKUPS),
        ] {
            let value = value.as_u64().and_then(|n| u16::try_from(n).ok());
            *own = value.map_or(*own, |n| n.min(most));
        }
    }
    /// A new send of this track.
    pub fn send(&self, track: &Track, depth: brotools_engine::PanDepth, bus: String) -> BusSend {
        let place = || track.pan.unwrap_or(routes::wide(depth));
        BusSend {
            bus,
            gain: if self.quiet_sends { 0. } else { 1. },
            pan: (!self.follow_pan).then(place),
            ..Default::default()
        }
    }
    /// Gives a new fade its usual shape. One that was not heard in the clip, as it
    /// lay behind a cut, was none.
    pub fn shape(&self, old: &brotools_engine::Clip, new: &mut brotools_engine::Clip) {
        let ramps = |f: &brotools_engine::Fades| {
            let last = f.end.saturating_sub(f.fade_out);
            [f.first..f.first + f.fade_in, last..f.end]
        };
        let was = old.fades.as_ref().map_or([0..0, 0..0], ramps);
        let own = old.offset..old.offset + old.frames;
        let heard = |r: &std::ops::Range<u64>| r.start.max(own.start) < r.end.min(own.end);
        if let Some(fades) = &mut new.fades {
            let now = ramps(fades);
            let fresh = |n: usize| now[n] != was[n] && !now[n].is_empty() && !heard(&was[n]);
            if fresh(0) {
                fades.in_shape = self.fades[0];
            }
            if fresh(1) {
                fades.out_shape = self.fades[1];
            }
        }
    }
    /// Its part of a page.
    pub fn page(&mut self, ui: &mut egui::Ui, all: Rect, page: preferences::Page) {
        use preferences::{Page, check};
        let at = |top: f32, left: f32, h: f32, w: f32| {
            Rect::from_min_size(all.min + vec2(left, top), vec2(w, h))
        };
        let head = |ui: &egui::Ui, top: f32, word: &str| {
            let place = at(top, 14., 16., 300.).left_center();
            text(ui, place, Align2::LEFT_CENTER, 11., HEAD, word);
        };
        let name = |ui: &egui::Ui, top: f32, word: &str| {
            let place = at(top, 14., 18., 240.).right_center();
            text(ui, place, Align2::RIGHT_CENTER, 10., LABEL, word);
        };
        match page {
            Page::Display => {
                head(ui, 40., "Basics");
                let place = at(64., 14., 20., 420.);
                check(ui, place, &mut self.tips, "Show Tool Tips");
            }
            Page::Operation => {
                head(ui, 148., "Record");
                let word = "Latch Record Enable Buttons";
                check(ui, at(168., 14., 20., 260.), &mut self.latch, word);
                check(
                    ui,
                    at(168., 280., 20., 268.),
                    &mut self.direct_style,
                    "PEC/Direct Style Input Monitoring",
                );
                head(ui, 232., "Scrub/Shuttle");
                let place = at(252., 14., 20., 420.);
                check(ui, place, &mut self.scrubs, scrub::FOLLOWS);
                head(ui, 276., "Playback");
                name(ui, 296., "Disk Cache:");
                let place = at(296., 262., 18., 100.);
                choose(ui, place, "Disk Cache", &CACHES, &mut self.cache);
                let word = "Recordings longer than a sixteenth of it play from the disk. Counts when a session opens.";
                let place = at(316., 14., 18., 530.).left_center();
                text(ui, place, Align2::LEFT_CENTER, 10., LABEL, word);
                head(ui, 340., "Auto Backup");
                name(ui, 360., "Keep Most Recent Session Backups:");
                let value = egui::DragValue::new(&mut self.backups).range(0..=MOST_BACKUPS);
                let value = value.custom_formatter(|n, _| match n {
                    0. => "All".into(),
                    n => n.to_string(),
                });
                let value = value.custom_parser(|text| match text.trim() {
                    all if all.eq_ignore_ascii_case("all") => Some(0.),
                    n => n.parse().ok(),
                });
                ui.put(at(360., 262., 18., 70.), value);
            }
            Page::Editing => {
                let head_at = at(40., 318., 16., 230.).left_center();
                text(
                    ui,
                    head_at,
                    Align2::LEFT_CENTER,
                    11.,
                    HEAD,
                    "1–5 Number Keys Control",
                );
                for (i, word) in ["Zoom Presets", "Clip Effects Presets"]
                    .into_iter()
                    .enumerate()
                {
                    let place = at(64. + 25. * i as f32, 318., 20., 230.);
                    let button = skin::Radio::new(self.effects_keys == (i == 1), word);
                    if edit_dialogs::left(ui, place, button).clicked() {
                        self.effects_keys = i == 1;
                    }
                }
                head(ui, 310., "Default Fade Settings");
                for (n, own) in self.fades.iter_mut().enumerate() {
                    let left = 14. + 180. * n as f32;
                    let place = at(328., left, 18., 60.).left_center();
                    text(ui, place, Align2::LEFT_CENTER, 10., LABEL, FADES[n]);
                    let place = at(328., left + 62., 18., 100.);
                    let press = tracks::field(ui, place, FADES[n], named(&SHAPES, *own), true);
                    window::choices(&press, |ui| {
                        for (shape, word) in SHAPES {
                            ui.selectable_value(own, shape, word);
                        }
                    });
                }
                name(ui, 350., "QuickPunch/TrackPunch Crossfade Length:");
                let value = egui::DragValue::new(&mut self.punch).range(0..=50);
                ui.put(at(350., 262., 18., 70.), value.suffix(" ms"));
                name(ui, 371., "Levels of Undo:");
                let value = egui::DragValue::new(&mut self.undo).range(1..=128);
                ui.put(at(371., 262., 18., 70.), value);
                name(ui, 392., "Nudge Clip Gain By:");
                let value = egui::DragValue::new(&mut self.gain_step).range(1..=MOST_GAIN);
                let value = value.custom_formatter(|n, _| format!("{:.1}", n / 10.));
                let value = value.custom_parser(|text| {
                    let text = text.trim().replace(',', ".");
                    let text = text.trim_end_matches(|c: char| c.is_alphabetic());
                    Some(text.trim().parse::<f64>().ok()? * 10.)
                });
                ui.put(at(392., 262., 18., 70.), value.suffix(" dB"));
            }
            Page::Mixing => {
                head(ui, 40., "Setup");
                check(
                    ui,
                    at(298., 14., 20., 262.),
                    &mut self.compensate_keys,
                    "Compensate Side Chains",
                );
                check(
                    ui,
                    at(320., 14., 20., 262.),
                    &mut self.compensate_inputs,
                    "Compensate HW Inputs",
                );
                for (n, (on, word)) in [
                    (&mut self.quiet_sends, "Sends Default to -INF"),
                    (&mut self.follow_pan, "Send Pans Default to Follow Main Pan"),
                ]
                .into_iter()
                .enumerate()
                {
                    check(ui, at(62. + 22. * n as f32, 14., 20., 262.), on, word);
                }
                let place = at(40., 290., 16., 250.).left_center();
                text(ui, place, Align2::LEFT_CENTER, 11., HEAD, "Automation");
                let name = |ui: &egui::Ui, top: f32, word: &str| {
                    let place = at(top, 290., 18., 130.).right_center();
                    text(ui, place, Align2::RIGHT_CENTER, 10., LABEL, word);
                };
                for (top, word, own) in [
                    (64., "Touch Timeout:", &mut self.touch),
                    (88., "AutoMatch Time:", &mut self.auto_match),
                ] {
                    name(ui, top, word);
                    let value = egui::DragValue::new(own).range(0..=SLOWEST);
                    ui.put(at(top, 428., 18., 80.), value.suffix(" ms"));
                }
                let word = "Smooth and Thin Data After Pass";
                check(ui, at(114., 290., 20., 256.), &mut self.smooths, word);
                name(ui, 140., "Degree of Thinning:");
                let place = at(140., 428., 18., 80.);
                choose(ui, place, "Degree of Thinning", &THINS, &mut self.thin);
            }
            Page::Metering => {
                for (top, word, lights) in [
                    (100., "Clip Indication", &mut self.lights),
                    (204., "Peak Hold", &mut self.peaks),
                ] {
                    head(ui, top, word);
                    for (n, (own, word)) in Lights::ALL.into_iter().enumerate() {
                        let place = at(top + 24. + 22. * n as f32, 14., 20., 300.);
                        let button = skin::Radio::new(*lights == own, word);
                        if edit_dialogs::left(ui, place, button).clicked() {
                            *lights = own;
                        }
                    }
                }
            }
            Page::Processing => {
                head(ui, 40., "Import");
                let word = "Automatically Copy Files on Import";
                check(ui, at(62., 14., 20., 420.), &mut self.copies, word);
                let word = "For files that you drag from the Workspace.";
                let place = at(84., 34., 18., 420.).left_center();
                text(ui, place, Align2::LEFT_CENTER, 10., LABEL, word);
                name(ui, 112., "Sample Rate Conversion Quality:");
                let place = at(112., 262., 18., 150.);
                let id = "Sample Rate Conversion Quality";
                choose(ui, place, id, &Quality::ALL, &mut self.quality);
                head(ui, 152., "Time Compression and Expansion");
                name(ui, 178., "TC/E Plug-in");
                choose(
                    ui,
                    at(178., 262., 18., 150.),
                    "TC/E Plug-in",
                    &TCE_PLUGINS,
                    &mut self.tce_shift,
                );
                if self.tce_shift {
                    name(ui, 204., "Default Settings");
                    choose(
                        ui,
                        at(204., 262., 18., 150.),
                        "TC/E Default Settings",
                        &brotools_engine::Elastic::ALL,
                        &mut self.tce_mode,
                    );
                    text(
                        ui,
                        at(230., 14., 18., 500.).left_center(),
                        Align2::LEFT_CENTER,
                        10.,
                        LABEL,
                        "TC/E Trim prints a new file on tracks without Elastic Audio.",
                    );
                }
            }
            Page::Midi => {
                let word = "Use F11 for Wait for Note";
                check(ui, at(68., 14., 20., 420.), &mut self.f11, word);
                name(ui, 102., "Note Display, Middle C:");
                let place = at(102., 262., 18., 150.);
                choose(ui, place, "Note Display", &MIDDLES, &mut self.middle_c);
                name(ui, 128., "Global MIDI Playback Offset:");
                let value = egui::DragValue::new(&mut self.midi_offset);
                let value = value.range(-MOST_OFFSET..=MOST_OFFSET).suffix(" samples");
                ui.put(at(128., 262., 18., 110.), value);
            }
        }
    }
}
