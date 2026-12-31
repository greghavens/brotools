//! The preferences that are one choice each: what they are, where the file has
//! them, and their places in the window.
use super::*;
use brotools_engine::{FadeShape, Send as BusSend, Track};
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
const SHAPES: [(FadeShape, &str); 2] = [
    (FadeShape::Linear, "Linear"),
    (FadeShape::EqualPower, "Equal Power"),
];
const FADES: [&str; 3] = ["Fade In", "Fade Out", "Crossfade"];

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Usual {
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
}
impl Default for Usual {
    fn default() -> Self {
        Self {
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
        }
    }
}
fn named<T: Copy + PartialEq>(all: &[(T, &'static str)], own: T) -> &'static str {
    all.iter().find(|a| a.0 == own).map_or("", |a| a.1)
}
impl Usual {
    /// The page and the name of each setting in the file.
    pub fn written(&self) -> [(&'static str, &'static str, Value); 13] {
        let shape = |n: usize| named(&SHAPES, self.fades[n]).into();
        let lights = named(&Lights::ALL, self.lights).into();
        [
            ("display", "show_tool_tips", self.tips.into()),
            (
                "operation",
                "latch_record_enable_buttons",
                self.latch.into(),
            ),
            ("editing", "levels_of_undo", self.undo.into()),
            ("editing", "default_fade_in", shape(0)),
            ("editing", "default_fade_out", shape(1)),
            ("editing", "default_crossfade", shape(2)),
            ("editing", "punch_crossfade_ms", self.punch.into()),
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
        ]
    }
    /// What cannot be read stays as it is.
    pub fn read(&mut self, saved: &Value) {
        let [
            tips,
            latch,
            undo,
            first,
            last,
            cross,
            punch,
            quiet,
            pan,
            lights,
            f11,
            cache,
            scrubs,
        ] = self.written().map(|(page, name, _)| &saved[page][name]);
        for (own, value) in [
            (&mut self.tips, tips),
            (&mut self.latch, latch),
            (&mut self.quiet_sends, quiet),
            (&mut self.follow_pan, pan),
            (&mut self.f11, f11),
            (&mut self.scrubs, scrubs),
        ] {
            *own = value.as_bool().unwrap_or(*own);
        }
        let known = CACHES.iter().find(|c| *cache == c.0);
        self.cache = known.map_or(self.cache, |c| c.0);
        let number = |value: &Value| value.as_u64().and_then(|n| u8::try_from(n).ok());
        self.undo = number(undo).map_or(self.undo, |n| n.clamp(1, 128));
        self.punch = number(punch).map_or(self.punch, |n| n.min(50));
        for (own, value) in self.fades.iter_mut().zip([first, last, cross]) {
            *own = SHAPES.iter().find(|s| *value == s.1).map_or(*own, |s| s.0);
        }
        let known = Lights::ALL.iter().find(|l| *lights == l.1);
        self.lights = known.map_or(self.lights, |l| l.0);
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
                head(ui, 186., "Record");
                let word = "Latch Record Enable Buttons";
                check(ui, at(208., 14., 20., 420.), &mut self.latch, word);
                head(ui, 284., "Scrub/Shuttle");
                let place = at(306., 14., 20., 420.);
                check(ui, place, &mut self.scrubs, scrub::FOLLOWS);
                head(ui, 334., "Playback");
                name(ui, 356., "Disk Cache:");
                let (place, now) = (at(356., 262., 18., 100.), named(&CACHES, self.cache));
                let press = tracks::field(ui, place, "Disk Cache", now, true);
                window::choices(&press, |ui| {
                    for (size, word) in CACHES {
                        ui.selectable_value(&mut self.cache, size, word);
                    }
                });
                let word = "Recordings longer than a sixteenth of it play from the disk. Counts when a session opens.";
                let place = at(378., 14., 18., 530.).left_center();
                text(ui, place, Align2::LEFT_CENTER, 10., LABEL, word);
            }
            Page::Editing => {
                head(ui, 284., "Default Fade Settings");
                for (n, own) in self.fades.iter_mut().enumerate() {
                    let left = 14. + 180. * n as f32;
                    let place = at(308., left, 18., 60.).left_center();
                    text(ui, place, Align2::LEFT_CENTER, 10., LABEL, FADES[n]);
                    let place = at(308., left + 62., 18., 100.);
                    let press = tracks::field(ui, place, FADES[n], named(&SHAPES, *own), true);
                    window::choices(&press, |ui| {
                        for (shape, word) in SHAPES {
                            ui.selectable_value(own, shape, word);
                        }
                    });
                }
                name(ui, 336., "QuickPunch/TrackPunch Crossfade Length:");
                let value = egui::DragValue::new(&mut self.punch).range(0..=50);
                ui.put(at(336., 262., 18., 70.), value.suffix(" ms"));
                name(ui, 362., "Levels of Undo:");
                let value = egui::DragValue::new(&mut self.undo).range(1..=128);
                ui.put(at(362., 262., 18., 70.), value);
            }
            Page::Mixing => {
                head(ui, 146., "Setup");
                for (n, (on, word)) in [
                    (&mut self.quiet_sends, "Sends Default to -INF"),
                    (&mut self.follow_pan, "Send Pans Default to Follow Main Pan"),
                ]
                .into_iter()
                .enumerate()
                {
                    check(ui, at(170. + 24. * n as f32, 14., 20., 420.), on, word);
                }
            }
            Page::Metering => {
                head(ui, 100., "Clip Indication");
                for (n, (own, word)) in Lights::ALL.into_iter().enumerate() {
                    let place = at(124. + 22. * n as f32, 14., 20., 300.);
                    let button = egui::RadioButton::new(self.lights == own, word);
                    if ui.put(place, button).clicked() {
                        self.lights = own;
                    }
                }
            }
            Page::Midi => {
                let word = "Use F11 for Wait for Note";
                check(ui, at(68., 14., 20., 420.), &mut self.f11, word);
            }
        }
    }
}
