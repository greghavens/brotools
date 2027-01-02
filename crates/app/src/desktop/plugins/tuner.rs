//! Live input measurement and note targets for the native tuner.
use super::*;
use brotools_engine::plugins::Live;
use egui::{Align2, Color32, FontId, Stroke, pos2};

#[derive(Clone, Default)]
pub(super) struct Panel {
    edit: bool,
    frames: usize,
    source: usize,
    fresh: f64,
    last: f64,
    phase: f32,
    hz: Option<f32>,
}

fn name(key: i32, flat: bool, octave: bool) -> String {
    let labels = if flat {
        [
            "C", "Db", "D", "Eb", "E", "F", "Gb", "G", "Ab", "A", "Bb", "B",
        ]
    } else {
        [
            "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
        ]
    };
    let note = labels[key.rem_euclid(12) as usize];
    if octave {
        format!("{note}{}", key.div_euclid(12) - 1)
    } else {
        note.into()
    }
}
fn parse(s: &str) -> Option<f64> {
    let s = s.trim();
    if matches!(s, "--" | "–" | "") {
        return Some(20.);
    }
    let key = (21..=103).find(|&key| {
        [true, false]
            .iter()
            .any(|&flat| name(key, flat, true).eq_ignore_ascii_case(s))
    })?;
    Some(f64::from(key))
}

fn target(pitch: f32, locked: Option<i32>, custom: Option<&[i32]>, single: bool) -> Option<i32> {
    let closest = |key: i32| {
        if single {
            key + 12 * ((pitch - key as f32) / 12.).round() as i32
        } else {
            key
        }
    };
    let distance = |key: i32| (pitch - key as f32).abs();
    if let Some(key) = locked {
        return Some(closest(key));
    }
    match custom {
        Some(all) => all
            .iter()
            .copied()
            .map(closest)
            .min_by(|&a, &b| distance(a).total_cmp(&distance(b))),
        None => Some(pitch.round() as i32),
    }
}

impl Panel {
    pub(super) fn listen(&mut self, ctx: &egui::Context, live: Option<&Live>) {
        let source = live.map_or(0, |l| std::ptr::from_ref(l) as usize);
        if self.source != source {
            self.source = source;
            self.frames = 0;
            self.hz = None;
        }
        let now = ctx.input(|i| i.time);
        if let Some(live) = live {
            ctx.request_repaint_after(Duration::from_millis(40));
            if now - self.last >= 0.038 {
                self.last = now;
                if let Some((frames, hz)) = live.tuning()
                    && self.frames != frames
                {
                    self.hz = hz;
                    self.frames = frames;
                    self.fresh = now;
                }
            }
        }
        if now - self.fresh > 0.3 {
            self.hz = None;
        }
    }

    fn meter(&mut self, ui: &mut egui::Ui, cents: Option<f32>, strobe: bool) {
        let (area, _) =
            ui.allocate_exact_size(vec2(ui.available_width(), 62.), egui::Sense::hover());
        let p = ui.painter_at(area);
        p.rect_filled(area, 4., Color32::from_rgb(15, 23, 25));
        let center = area.center().x;
        let x = |n: f32| center + n * (area.width() - 44.) / 100.;
        let ink = if cents.is_some_and(|n| n.abs() < 3.) {
            Color32::from_rgb(94, 237, 162)
        } else {
            Color32::from_rgb(255, 194, 102)
        };
        for i in -10..=10 {
            let at = x((i * 5) as f32);
            let major = i % 5 == 0;
            p.vline(
                at,
                (area.top() + 4.)..=(area.top() + if major { 15. } else { 9. }),
                Stroke::new(1_f32, Color32::GRAY),
            );
            if major {
                p.text(
                    pos2(at, area.top() + 16.),
                    Align2::CENTER_TOP,
                    format!("{:+}", i * 5),
                    FontId::monospace(11.),
                    Color32::LIGHT_GRAY,
                );
            }
        }
        if let Some(amount) = cents {
            if strobe {
                let elapsed = ui.input(|i| i.stable_dt.min(0.1));
                self.phase = (self.phase + elapsed * amount.clamp(-50., 50.) * 3.).rem_euclid(24.);
                for i in -1..=(area.width() / 24.) as i32 {
                    let left = area.left() + self.phase + i as f32 * 24.;
                    p.rect_filled(
                        Rect::from_min_size(pos2(left, area.top() + 35.), vec2(10., 18.)),
                        1.,
                        ink,
                    );
                }
            } else {
                let at = x(amount.clamp(-50., 50.));
                p.line_segment(
                    [pos2(center, area.bottom() - 3.), pos2(at, area.top() + 7.)],
                    Stroke::new(2_f32, ink),
                );
                p.circle_filled(pos2(at, area.top() + 7.), 3., ink);
            }
        }
    }

    pub(super) fn show(&mut self, ui: &mut egui::Ui, s: &Spec, insert: &mut Insert) {
        let p = s.params;
        let mut values = p
            .iter()
            .map(|param| insert.value(param))
            .collect::<Vec<_>>();
        let mut toggle = |ui: &mut egui::Ui, i: usize, label: &str| {
            let mut on = values[i] > 0.5;
            if ui.checkbox(&mut on, label).changed() {
                values[i] = u8::from(on) as f32;
            }
        };
        egui::Frame::new().inner_margin(10.).show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(5., 5.);
            ui.horizontal(|ui| {
                toggle(ui, 1, "Auto");
                toggle(ui, 6, "Strobe");
                toggle(ui, 7, "Chromatic");
                toggle(ui, 8, "Single octave");
                toggle(ui, 9, "Flats");
                ui.toggle_value(&mut self.edit, "Edit notes");
            });
        });
        egui::Frame::new().inner_margin(10.).show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(5., 6.);
            let auto = values[1] > 0.5;
            if auto && insert.value(&p[1]) < 0.5 {
                values[4] = 0.;
            }
            let (chrm, single, flats) = (values[7] > 0.5, values[8] > 0.5, values[9] > 0.5);
            let mut octave = values[10].round() as i32;
            let locked = values[2].round() as i32;
            let keys = values[11..]
                .iter()
                .map(|x| x.round() as i32)
                .filter(|&k| k >= 21)
                .collect::<Vec<_>>();
            let pitch = self.hz.map(|hz| 69. + 12. * (hz / values[0]).log2());
            let lock = (!auto).then_some(locked);
            let target = pitch
                .and_then(|tone| target(tone, lock, (!chrm).then_some(&keys), single))
                .or(lock);
            let cents = pitch.zip(target).map(|(p, k)| 100. * (p - k as f32));
            ui.horizontal(|ui| {
                let note = target.map_or_else(|| "—".into(), |k| name(k, flats, !single));
                ui.heading(note);
                let hz = self
                    .hz
                    .map_or_else(|| "No input".into(), |v| format!("{v:.2} Hz"));
                ui.monospace(hz);
                if let Some(cents) = cents {
                    ui.monospace(format!("{cents:+.1} cents"));
                }
                ui.separator();
                ui.label("A4");
                ui.add(
                    egui::DragValue::new(&mut values[0])
                        .range(400.0..=480.)
                        .speed(0.1)
                        .suffix(" Hz"),
                );
                if !auto && values[4] > 0.5 && values[3] > 0. {
                    ui.label("Tone playing");
                }
            });
            self.meter(ui, cents, values[6] > 0.5);
            if self.edit {
                ui.label("Custom targets · A0 to G7 · type -- to clear a note");
                ui.add_enabled_ui(!chrm, |ui| {
                    egui::Grid::new("tuner notes")
                        .num_columns(6)
                        .show(ui, |ui| {
                            for (i, key) in values[11..].iter_mut().enumerate() {
                                let format = move |v: f64, _: std::ops::RangeInclusive<usize>| {
                                    if v < 21. {
                                        "--".into()
                                    } else {
                                        name(v.round() as i32, flats, true)
                                    }
                                };
                                ui.add(
                                    egui::DragValue::new(key)
                                        .range(20.0..=103.)
                                        .speed(0.1)
                                        .fixed_decimals(0)
                                        .custom_formatter(format)
                                        .custom_parser(parse),
                                );
                                if i % 6 == 5 {
                                    ui.end_row();
                                }
                            }
                        });
                });
            } else {
                ui.horizontal(|ui| {
                    if chrm {
                        if ui.small_button("−").clicked() {
                            octave = (octave - 1).max(0);
                        }
                        ui.label(format!("Octave {octave}"));
                        if ui.small_button("+").clicked() {
                            octave = (octave + 1).min(8);
                        }
                        values[10] = octave as f32;
                    } else if keys.is_empty() {
                        ui.label("Choose a tuning preset or edit the note targets.");
                    } else {
                        ui.label("Custom tuning");
                    }
                });
                let buttons = if chrm {
                    (0..12).map(|n| n + (octave + 1) * 12).collect()
                } else {
                    keys
                };
                ui.horizontal_wrapped(|ui| {
                    for key in buttons {
                        let on = target.is_some_and(|k| {
                            if single || (auto && chrm) {
                                (k - key) % 12 == 0
                            } else {
                                k == key
                            }
                        });
                        let b = egui::Button::selectable(on, name(key, flats, !single))
                            .min_size(vec2(40., 25.));
                        if ui.add(b).clicked() {
                            values[1] = 0.;
                            values[2] = key as f32;
                            values[4] =
                                u8::from(values[3] > 0. && (locked != key || values[4] < 0.5))
                                    as f32;
                        }
                    }
                });
            }
            ui.separator();
            ui.horizontal(|ui| {
                ui.label("Test tone");
                egui::ComboBox::from_id_salt("wave")
                    .width(82.)
                    .selected_text(p[3].choices[values[3] as usize])
                    .show_ui(ui, |ui| {
                        for (i, &wave) in p[3].choices.iter().enumerate() {
                            if ui
                                .selectable_value(&mut values[3], i as f32, wave)
                                .clicked()
                            {
                                values[4] = 0.;
                            }
                        }
                    });
                let button = if !auto && values[4] > 0.5 {
                    "Stop"
                } else {
                    "Play"
                };
                if ui
                    .add_enabled(values[3] > 0., egui::Button::new(button))
                    .clicked()
                {
                    values[1] = 0.;
                    values[4] = u8::from(values[4] < 0.5) as f32;
                }
                ui.add(egui::Slider::new(&mut values[5], -90.0..=0.).suffix(" dB"));
                ui.label(name(values[2] as i32, flats, true));
            });
        });
        for (param, value) in p.iter().zip(values) {
            if insert.value(param) != value {
                insert.turn(param, value);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn chromatic_locked_and_string_targets_use_the_chosen_octave() {
        let pitch = 69. + 12. * (445.2_f32 / 440.).log2();
        let note = target(pitch, None, None, false).unwrap();
        assert_eq!(note, 69);
        assert!((100. * (pitch - note as f32) - 20.34).abs() < 0.1);
        assert_eq!(target(pitch, Some(57), None, false), Some(57));
        assert_eq!(target(pitch, Some(57), None, true), Some(69));
        assert_eq!(target(40.1, None, Some(&[38, 45, 50]), false), Some(38));
        assert_eq!(target(70., None, Some(&[46]), true), Some(70));
        assert_eq!(parse("Eb2"), parse("D#2"));
        assert_eq!(parse("A0"), Some(21.));
        assert_eq!(parse("G7"), Some(103.));
        assert_eq!(parse("G#7"), None);
        assert_eq!(parse("--"), Some(20.));
    }
}
