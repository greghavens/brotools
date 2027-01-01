//! Dialogs that commands of the Edit and Clip menus open.
use super::*;
use brotools_engine::timecode::Film;
use brotools_engine::{Clips, FadeShape, LoopTo, Meter, Place, Unloop};
use edits::Command;
use egui::Key;
use preferences::FadePreset;
use rulers::{Bars, Units};
use skin::*;

pub(super) enum Dialog {
    /// An action that needs leave to change locked clips.
    Locked(Box<edits::Waiting>),
    NewAux(usize, Option<usize>, String),
    CopySend(sends::CopyMix),
    Crossfade(FadePreset),
    Space(u64),
    Repeat(u32),
    Shift(Shift),
    Loop(Loop),
    Unloop,
    /// Names one clip after the other.
    Rename {
        left: Vec<((usize, usize), String)>,
        named: Vec<((usize, usize), String)>,
    },
    /// Milliseconds that each cut lies ahead of the grid.
    Grid(u32),
    Transients(u32),
    Beat(beats::Ask),
    /// The number of a bar and its new one.
    Number(i64, i64),
    FilmPosition {
        sample: u64,
        text: String,
    },
    /// The bar and beat of a line of Beat Detective.
    Trigger {
        at: u64,
        place: String,
    },
    /// New beats from Beat Detective, and whether notes stay on their samples.
    Realign(Vec<(u64, Place)>, Meter, bool),
    /// Pitch and length of clips.
    Elastic(elastic::Properties),
}
impl Dialog {
    fn title(&self) -> &'static str {
        match self {
            Self::Locked(_) => "Bro Tools",
            Self::NewAux(..) => "New Track",
            Self::CopySend(_) => "Copy to Send",
            Self::Crossfade(..) => "Crossfade",
            Self::Space(_) => "Space Clips",
            Self::Repeat(_) => "Repeat",
            Self::Shift(_) => "Shift",
            Self::Loop(l) if l.settings => "Loop Crossfade",
            Self::Loop(_) => "Clip Looping",
            Self::Unloop => "Remove or Flatten Clip Loops",
            Self::Rename { .. } => "Name",
            Self::Grid(_) | Self::Transients(_) => "Pre-Separate Amount",
            Self::Beat(_) => "Bar|Beat Markers",
            Self::FilmPosition { .. } => "Redefine Current Feet+Frames Position",
            Self::Number(..) => "Renumber Bars",
            Self::Trigger { .. } => "Identify Trigger",
            Self::Realign(..) => "Realign Session",
            Self::Elastic(_) => "Elastic Properties",
        }
    }
}
pub(super) struct Shift {
    later: bool,
    frames: u64,
    /// Lengths are counted from here, as bars differ in length.
    from: u64,
    /// The field with the keyboard, and what was typed so far.
    typed: Option<(Units, String)>,
    /// What `frames` was read from.
    read: Option<(Units, String)>,
}
pub(super) struct Loop {
    how: How,
    count: u32,
    length: String,
    from: u64,
    units: Units,
    fade: bool,
    /// The crossfade settings are open.
    settings: bool,
    ms: u32,
    shape: FadeShape,
}
#[derive(Clone, Copy, PartialEq)]
enum How {
    Count,
    Length,
    Next,
}

/// Reads a length as the counter writes it. Bars are counted from `from` on,
/// or up to it when the length goes backwards.
pub(super) fn read_length(
    units: Units,
    text: &str,
    from: u64,
    later: bool,
    bars: &Bars,
) -> Option<u64> {
    let text = text.trim();
    let rate = u128::from(bars.rate());
    let parts = |s: &str| {
        let all = s.split('|').map(|p| p.trim().parse::<u64>().ok());
        all.collect::<Option<Vec<_>>>()
    };
    match units {
        Units::Samples => text.parse().ok(),
        Units::Feet => {
            let by = i64::try_from(Film::read(text)?).ok().filter(|n| *n >= 0)?;
            let to = bars
                .film
                .step(from, if later { by } else { -by }, bars.rate())?;
            Some(to.abs_diff(from))
        }
        Units::Timecode => {
            let by = i64::try_from(bars.code.rate.read(text)?).ok()?;
            let to = bars
                .code
                .step(from, if later { by } else { -by }, bars.rate())?;
            Some(to.abs_diff(from))
        }
        Units::Minutes => {
            let (minutes, seconds) = text.rsplit_once(':').unwrap_or(("0", text));
            let (seconds, rest) = seconds.split_once('.').unwrap_or((seconds, ""));
            let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
            if !digits(rest) {
                return None;
            }
            let ms = format!("{rest:0<3}").get(..3)?.parse::<u128>().ok()?;
            let seconds = seconds.trim().parse::<u32>().ok()?;
            let whole = u128::from(minutes.trim().parse::<u32>().ok()?) * 60 + u128::from(seconds);
            // The first frame that is shown like this again.
            u64::try_from(((whole * 1_000 + ms) * rate).div_ceil(1_000)).ok()
        }
        Units::Bars => {
            let mut want = parts(text)?;
            if want.len() > 3 {
                return None;
            }
            want.resize(3, 0);
            let written = |by: u64| match later {
                true => bars.length(from, from + by),
                false => bars.length(from - by, from),
            };
            let reached = |by| parts(&written(by)).is_some_and(|w| w >= want);
            // No session is a hundred hours long.
            let most = u64::from(bars.rate()) * 360_000;
            let (mut low, mut high) = (0, if later { most } else { from.min(most) });
            if !reached(high) {
                return None;
            }
            while low < high {
                let middle = low + (high - low) / 2;
                match reached(middle) {
                    true => high = middle,
                    false => low = middle + 1,
                }
            }
            // Whole ticks, not the first frame that rounds to them.
            let whole = match later {
                true => bars.whole(from + low).saturating_sub(bars.whole(from)),
                false => bars.whole(from).saturating_sub(bars.whole(from - low)),
            };
            // Off the ticks that can end at another one.
            let fits = later || whole <= from;
            let same = fits && written(whole) == written(low);
            Some(if same { whole } else { low })
        }
    }
}

/// A place in a dialog, as top, left, height and width.
pub(super) fn at(ui: &egui::Ui, top: f32, left: f32, high: f32, wide: f32) -> Rect {
    Rect::from_min_size(ui.max_rect().min + vec2(left, top), vec2(wide, high))
}
pub(super) fn sized(ui: &mut egui::Ui, high: f32, wide: f32, add: impl FnOnce(&mut egui::Ui)) {
    let (r, _) = ui.allocate_exact_size(vec2(wide, high), egui::Sense::hover());
    ui.scope_builder(egui::UiBuilder::new().max_rect(r), add);
}
pub(super) fn label(ui: &egui::Ui, place: Rect, align: Align2, name: &str) {
    let x = match align.x() {
        egui::Align::Min => place.left(),
        egui::Align::Center => place.center().x,
        egui::Align::Max => place.right(),
    };
    text(ui, pos2(x, place.center().y), align, 11., HEAD, name);
}
/// The button on the right is the one that Enter presses.
pub(super) fn press(ui: &mut egui::Ui, place: Rect, name: &str, main: bool) -> bool {
    let face = if main { PICKED } else { FACE };
    let button = egui::Button::new(RichText::new(name).size(11.)).fill(face);
    ui.put(place, button).clicked()
}

#[cfg(test)]
#[test]
fn curved_fade_commands_and_loop_default() -> Result<()> {
    let mut w = tools::tests::Window::new()?;
    let s = &mut w.studio;
    s.rework("", |doc, _, _| {
        let mut clip = doc.tracks[0].clips[0].clone();
        clip.frames = 1000;
        doc.tracks[0].clips = [0, 800, 1600]
            .map(|start| brotools_engine::Clip {
                start,
                ..clip.clone()
            })
            .to_vec();
        Ok(Default::default())
    })?;
    s.selection = Some((0, 0));
    s.put_insertion(900);
    s.preferences.usual.fades[2] = FadeShape::Slow;
    s.ask_loop();
    assert!(matches!(s.editing.dialog.take(),Some(Dialog::Loop(l)) if l.shape==FadeShape::Slow));
    s.preferences.crossfades[0] = Some(serde_json::from_str(r#"["fast",true]"#)?);
    let linked = FadePreset(FadeShape::Fast, true, None);
    assert_eq!(s.preferences.crossfades[0], Some(linked));
    assert_eq!(serde_json::to_string(&linked)?, r#"["fast",true]"#);
    let bent = FadePreset(FadeShape::Bent(128), true, Some(FadeShape::BentS(-942)));
    assert_eq!(
        serde_json::from_str::<FadePreset>(&serde_json::to_string(&bent)?)?,
        bent
    );
    let pair = FadePreset(FadeShape::Fast, true, Some(FadeShape::Slow));
    assert_eq!(
        serde_json::from_str::<FadePreset>(&serde_json::to_string(&pair)?)?,
        pair
    );
    s.ask_crossfade();
    assert!(matches!(
        s.editing.dialog,
        Some(Dialog::Crossfade(FadePreset(FadeShape::Slow, false, None)))
    ));
    let before = s.doc.clone();
    let key = |key, modifiers| {
        vec![egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }]
    };
    w.frame(key(Key::Num1, start::START));
    assert!(matches!(
        w.studio.editing.dialog,
        Some(Dialog::Crossfade(FadePreset(FadeShape::Fast, true, None)))
    ));
    w.frame(key(Key::Escape, egui::Modifiers::NONE));
    let s = &mut w.studio;
    assert!(s.editing.dialog.is_none());
    assert_eq!(before, s.doc);
    for batch in [false, true] {
        s.run(Action::Crossfade {
            batch,
            shape: FadeShape::Fast,
            outgoing: batch.then_some(FadeShape::Slow),
        })?;
        let clips = &s.doc.as_ref().unwrap().tracks[0].clips;
        let out = if batch {
            FadeShape::Slow
        } else {
            FadeShape::Fast
        };
        assert_eq!(clips[0].fades.unwrap().out_shape, out);
        if batch {
            assert_eq!(clips[1].fades.unwrap().out_shape, out);
            assert_eq!(clips[2].fades.unwrap().in_shape, FadeShape::Fast);
            assert!(clips[1].crossfades(&clips[2]));
        }
        assert_eq!(clips[1].fades.unwrap().in_shape, FadeShape::Fast);
        assert_eq!(clips[2].fades.is_some(), batch);
        s.run(Action::Undo(false))?;
        s.selection = Some((0, 0));
    }
    s.run(Action::Crossfade {
        batch: bent.1,
        shape: bent.0,
        outgoing: bent.2,
    })?;
    for pair in s.doc.as_ref().unwrap().tracks[0].clips.windows(2) {
        assert_eq!(pair[0].fades.unwrap().out_shape, bent.2.unwrap());
        assert_eq!(pair[1].fades.unwrap().in_shape, bent.0);
        assert!(pair[0].crossfades(&pair[1]));
    }
    s.run(Action::Undo(false))?;
    assert_eq!(s.doc, before);
    Ok(())
}
impl Studio {
    fn open_edit(&mut self, dialog: Dialog) {
        if self.in_lane() {
            self.status = format!("Error · {}", lane_edit::CLIPS);
            return;
        }
        match self.area() {
            Ok(_) => self.editing.dialog = Some(dialog),
            Err(e) => self.status = format!("Error · {e}"),
        }
    }
    pub(super) fn ask_repeat(&mut self) {
        // Notes repeat too, and points in a lane.
        let notes = self
            .doc
            .as_ref()
            .zip(self.span.as_ref())
            .is_some_and(|(doc, span)| {
                let all = clipboard::Holds::Notes.reach(doc, span.tracks());
                self.ranged() && !all.is_empty()
            });
        match self.chosen_lane().is_some() && self.ranged() || notes && !self.in_lane() {
            true => self.editing.dialog = Some(Dialog::Repeat(1)),
            false => self.open_edit(Dialog::Repeat(1)),
        }
    }
    pub(super) fn ask_send_track(&mut self, i: usize, slot: Option<usize>) {
        self.editing.dialog = Some(Dialog::NewAux(i, slot, String::new()));
    }
    pub(super) fn ask_copy_send(&mut self) {
        if self.doc.is_none() {
            return;
        }
        self.editing.dialog = Some(Dialog::CopySend(sends::CopyMix {
            number: 1,
            level: true,
            mute: false,
            pan: false,
            automation: false,
        }));
    }
    pub(super) fn ask_crossfade(&mut self) {
        self.open_edit(Dialog::Crossfade(FadePreset(
            self.preferences.usual.fades[2],
            false,
            None,
        )));
    }
    pub(super) fn ask_space(&mut self) {
        self.open_edit(Dialog::Space(0));
    }
    pub(super) fn ask_shift(&mut self) {
        let from = self.area().map_or(0, |a| a.range.start);
        self.open_edit(Dialog::Shift(Shift {
            later: true,
            frames: 0,
            from,
            typed: None,
            read: None,
        }));
    }
    pub(super) fn ask_loop(&mut self) {
        let units = self.units;
        let from = self.area().map_or(0, |a| a.range.start);
        self.open_edit(Dialog::Loop(Loop {
            how: How::Count,
            count: 2,
            length: String::new(),
            from,
            units,
            fade: false,
            settings: false,
            ms: 10,
            shape: self.preferences.usual.fades[2],
        }));
    }
    pub(super) fn ask_unloop(&mut self) {
        self.open_edit(Dialog::Unloop);
    }
    pub(super) fn ask_grid(&mut self) {
        self.open_edit(Dialog::Grid(0));
    }
    pub(super) fn ask_transients(&mut self) {
        self.open_edit(Dialog::Transients(0));
    }
    /// One name for every selected clip or clip group, in order.
    pub(super) fn ask_names(&mut self) {
        let list = || -> Result<Vec<_>> {
            if self.in_lane() {
                return Err(lane_edit::CLIPS.into());
            }
            let area = self.area()?;
            let doc = self.doc.as_ref().ok_or("open a session")?;
            let (mut left, mut seen) = (Vec::new(), Clips::new());
            for one in area.clips {
                if seen.contains(&one) {
                    continue;
                }
                seen.extend(doc.whole_clips(&Clips::from([one]))?);
                let clip = &doc.tracks[one.0].clips[one.1];
                left.push((one, clip_view::name(clip)));
            }
            if left.is_empty() {
                return Err("select one or more whole clips first".into());
            }
            left.reverse();
            Ok(left)
        };
        match list() {
            Ok(left) => {
                self.editing.dialog = Some(Dialog::Rename {
                    left,
                    named: vec![],
                });
            }
            Err(e) => self.status = format!("Error · {e}"),
        }
    }

    /// Names were typed that no clip has yet, or an edit waits for leave.
    pub(super) fn renaming(&self) -> bool {
        if matches!(self.editing.dialog, Some(Dialog::Locked(_))) {
            return true;
        }
        let Some(Dialog::Rename { left, named }) = &self.editing.dialog else {
            return false;
        };
        let clip = |at: &(usize, usize)| self.doc.as_ref()?.tracks.get(at.0)?.clips.get(at.1);
        let new = |(at, name): &((usize, usize), String)| {
            clip(at).is_some_and(|clip| clip_view::name(clip) != *name)
        };
        left.iter().chain(named).any(new)
    }

    pub(super) fn ask_film_position(&mut self) {
        let Some(doc) = &self.doc else { return };
        let here = self
            .timeline_range()
            .map_or(self.insertion(), |range| range.start);
        let film = doc.grouping.film;
        let sample = film.nearest(here, doc.sample_rate);
        self.editing.dialog = Some(Dialog::FilmPosition {
            sample,
            text: Film::label(film.at(sample, doc.sample_rate)),
        });
    }

    pub(super) fn edit_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut dialog) = self.editing.dialog.take() else {
            return;
        };
        let mut done = ctx.input(|i| i.key_pressed(Key::Escape));
        let mut ok = ctx.input(|i| i.key_pressed(Key::Enter));
        let mut flatten = false;
        let mut save_crossfade = None;
        let empty = blank();
        let doc = self.doc.as_ref().unwrap_or(&empty);
        let bars = Bars::new(doc, &self.score);
        let id = egui::Id::new("edit dialog").with(std::mem::discriminant(&dialog));
        let frame = egui::Frame::popup(&ctx.style()).inner_margin(0);
        egui::Modal::new(id).frame(frame).show(ctx, |ui| {
            ui.spacing_mut().button_padding = vec2(4., 0.);
            ui.spacing_mut().item_spacing.y = 0.;
            ui.vertical_centered(|ui| {
                ui.add_space(4.);
                ui.label(RichText::new(dialog.title()).size(11.).color(HEAD));
                ui.add_space(3.);
            });
            match &mut dialog {
                Dialog::Locked(_) => sized(ui, 92., 330., |ui| {
                    let place = at(ui, 14., 16., 17., 298.);
                    label(
                        ui,
                        place,
                        Align2::LEFT_CENTER,
                        "Some of these clips are edit locked.",
                    );
                    let place = at(ui, 32., 16., 17., 298.);
                    label(ui, place, Align2::LEFT_CENTER, "Allow this edit anyway?");
                    done |= press(ui, at(ui, 63., 152., 17., 78.), "Cancel", false);
                    ok |= press(ui, at(ui, 63., 237., 17., 78.), "Allow", true);
                }),
                Dialog::NewAux(_, _, name) => sized(ui, 102., 300., |ui| {
                    label(
                        ui,
                        at(ui, 9., 14., 18., 270.),
                        Align2::LEFT_CENTER,
                        "New auxiliary track name",
                    );
                    let edit = ui.put(
                        at(ui, 32., 14., 20., 272.),
                        egui::TextEdit::singleline(name),
                    );
                    first(ui, &edit);
                    done |= press(ui, at(ui, 72., 120., 17., 78.), "Cancel", false);
                    ok |= press(ui, at(ui, 72., 208., 17., 78.), "Create", true);
                }),
                Dialog::CopySend(own) => sized(ui, 187., 312., |ui| {
                    label(
                        ui,
                        at(ui, 12., 16., 18., 92.),
                        Align2::LEFT_CENTER,
                        "Send number",
                    );
                    let last = doc
                        .tracks
                        .iter()
                        .map(|t| t.routing.sends.len())
                        .max()
                        .unwrap_or(1)
                        .max(1);
                    ui.put(
                        at(ui, 12., 116., 18., 70.),
                        egui::DragValue::new(&mut own.number).range(1..=last),
                    );
                    for (n, (flag, title)) in [
                        (&mut own.level, "Volume"),
                        (&mut own.mute, "Mute"),
                        (&mut own.pan, "Pan"),
                        (&mut own.automation, "Copy entire automation curves"),
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        ui.put(
                            at(ui, 37. + n as f32 * 21., 16., 19., 280.),
                            egui::Checkbox::new(flag, title),
                        );
                    }
                    label(
                        ui,
                        at(ui, 124., 16., 18., 282.),
                        Align2::LEFT_CENTER,
                        "Replaces selected controls on the entire send.",
                    );
                    done |= press(ui, at(ui, 157., 135., 17., 78.), "Cancel", false);
                    ok |= press(ui, at(ui, 157., 219., 17., 78.), "Copy", true);
                }),
                Dialog::Crossfade(preset) => {
                    ui.set_width(310.);
                    if let Some(saved) =
                        preferences::preset_files(ui, "Crossfade", || *preset, &mut self.status)
                    {
                        *preset = saved;
                    }
                    if let Some((i, save)) = preferences::preset_buttons(
                        ui,
                        self.preferences.crossfades.map(|v| v.is_some()),
                    ) {
                        if save {
                            save_crossfade = Some((i, *preset));
                        } else if let Some(saved) = self.preferences.crossfades[i] {
                            *preset = saved;
                        }
                    }
                    let FadePreset(shape, batch, outgoing) = preset;
                    let mut linked = outgoing.is_none();
                    if ui
                        .checkbox(&mut linked, "Link incoming and outgoing curves")
                        .changed()
                    {
                        *outgoing = (!linked).then_some(*shape);
                    }
                    let curves = |ui: &mut egui::Ui, value: &mut FadeShape| {
                        let (mut base, mut slope) = match *value {
                            FadeShape::Bent(n) => (FadeShape::Linear, n),
                            FadeShape::BentS(n) => (FadeShape::SCurve, n),
                            other => (other, 0),
                        };
                        let initial = base;
                        ui.horizontal_wrapped(|ui| {
                            for (curve, name) in usual::SHAPES {
                                skin::radio_value(ui, &mut base, curve, name);
                            }
                        });
                        if base != initial {
                            slope = 0;
                        }
                        if matches!(base, FadeShape::Linear | FadeShape::SCurve) {
                            ui.horizontal(|ui| {
                                ui.add(egui::Slider::new(&mut slope, -1000..=1000).text("Slope"));
                                if ui.button("Reset").clicked() {
                                    slope = 0;
                                }
                            });
                        }
                        *value = match (base, slope) {
                            (_, 0) => base,
                            (FadeShape::Linear, n) => FadeShape::Bent(n),
                            (FadeShape::SCurve, n) => FadeShape::BentS(n),
                            _ => base,
                        };
                    };
                    if let Some(out) = outgoing {
                        ui.label("Outgoing");
                        curves(ui, out);
                        ui.label("Incoming");
                    }
                    curves(ui, shape);
                    ui.checkbox(batch, "Every overlap on the selected track");
                    dialogs::buttons(ui, "Apply", &mut ok, &mut done);
                }
                Dialog::Space(gap) => sized(ui, 87., 210., |ui| {
                    label(
                        ui,
                        at(ui, 17., 12., 18., 95.),
                        Align2::LEFT_CENTER,
                        "Gap (samples)",
                    );
                    let edit = ui.put(
                        at(ui, 18., 107., 17., 90.),
                        egui::DragValue::new(gap).range(0..=u32::MAX as u64),
                    );
                    first(ui, &edit);
                    done |= press(ui, at(ui, 58., 25., 17., 78.), "Cancel", false);
                    ok |= press(ui, at(ui, 58., 109., 17., 78.), "OK", true);
                }),
                Dialog::Repeat(times) => sized(ui, 87., 188., |ui| {
                    let place = at(ui, 17., 16., 18., 100.);
                    label(ui, place, Align2::LEFT_CENTER, "Number of Repeats:");
                    let value = egui::DragValue::new(times).range(1..=999);
                    let edit = ui.put(at(ui, 18., 123., 17., 44.), value);
                    first(ui, &edit);
                    done |= press(ui, at(ui, 58., 13., 17., 78.), "Cancel", false);
                    ok |= press(ui, at(ui, 58., 97., 17., 78.), "OK", true);
                }),
                Dialog::Grid(ms) | Dialog::Transients(ms) => sized(ui, 88., 187., |ui| {
                    let value = egui::DragValue::new(ms).range(0..=99);
                    let edit = ui.put(at(ui, 24., 24., 17., 69.), value);
                    first(ui, &edit);
                    let place = at(ui, 24., 97., 18., 40.);
                    label(ui, place, Align2::LEFT_CENTER, "msec");
                    done |= press(ui, at(ui, 59., 12., 17., 78.), "Cancel", false);
                    ok |= press(ui, at(ui, 59., 97., 17., 78.), "OK", true);
                }),
                Dialog::Trigger { place, .. } => sized(ui, 88., 210., |ui| {
                    label(
                        ui,
                        at(ui, 17., 16., 18., 60.),
                        Align2::LEFT_CENTER,
                        "Location:",
                    );
                    let edit = egui::TextEdit::singleline(place);
                    let edit = ui.put(at(ui, 17., 82., 18., 112.), edit);
                    first(ui, &edit);
                    done |= press(ui, at(ui, 58., 32., 17., 78.), "Cancel", false);
                    ok |= press(ui, at(ui, 58., 116., 17., 78.), "OK", true);
                }),
                Dialog::FilmPosition { sample, text } => sized(ui, 137., 320., |ui| {
                    let code = bars.code.show(*sample, bars.rate());
                    label(
                        ui,
                        at(ui, 14., 16., 18., 288.),
                        Align2::LEFT_CENTER,
                        &format!("Timecode  {code}     Film  {} fps", bars.film.rate.name()),
                    );
                    label(
                        ui,
                        at(ui, 40., 16., 18., 132.),
                        Align2::LEFT_CENTER,
                        "Feet+Frames:",
                    );
                    let valid = Film::read(text)
                        .and_then(|v| bars.film.redefined(*sample, bars.rate(), v))
                        .is_some();
                    let edit = egui::TextEdit::singleline(text).text_color(if valid {
                        NUMBER
                    } else {
                        RED
                    });
                    let edit = ui.put(at(ui, 40., 151., 18., 153.), edit);
                    first(ui, &edit);
                    label(
                        ui,
                        at(ui, 66., 16., 18., 288.),
                        Align2::LEFT_CENTER,
                        "Use frames 00–15, e.g. 12+04 or -0+01.",
                    );
                    done |= press(ui, at(ui, 102., 140., 17., 78.), "Cancel", false);
                    ok |= press(ui, at(ui, 102., 226., 17., 78.), "OK", true);
                }),
                Dialog::Number(from, to) => sized(ui, 114., 188., |ui| {
                    let rows = [("Renumber bar:", from), ("To bar:", to)];
                    for (n, (name, value)) in rows.into_iter().enumerate() {
                        let y = 17. + 26. * n as f32;
                        label(ui, at(ui, y, 16., 18., 90.), Align2::LEFT_CENTER, name);
                        // Unlimited: a number that cannot be is refused, not
                        // replaced by another.
                        let value = egui::DragValue::new(value);
                        let edit = ui.put(at(ui, y, 111., 17., 60.), value);
                        if n == 0 {
                            first(ui, &edit);
                        }
                    }
                    done |= press(ui, at(ui, 85., 13., 17., 78.), "Cancel", false);
                    ok |= press(ui, at(ui, 85., 97., 17., 78.), "Renumber", true);
                }),
                Dialog::Beat(ask) => sized(ui, 124., 300., |ui| {
                    let place = at(ui, 8., 16., 84., 268.);
                    ui.scope_builder(egui::UiBuilder::new().max_rect(place), |ui| ask.show(ui));
                    done |= press(ui, at(ui, 96., 124., 17., 78.), "Cancel", false);
                    ok |= press(ui, at(ui, 96., 209., 17., 78.), "OK", true);
                }),
                Dialog::Shift(shift) => sized(ui, 261., 245., |ui| {
                    shift_fields(ui, shift, &bars);
                    done |= press(ui, at(ui, 232., 70., 17., 78.), "Cancel", false);
                    ok |= press(ui, at(ui, 232., 155., 17., 78.), "OK", true);
                }),
                Dialog::Loop(l) if l.settings => sized(ui, 120., 260., |ui| {
                    let place = at(ui, 32., 14., 17., 90.);
                    label(ui, place, Align2::LEFT_CENTER, "Length (msec)");
                    let value = egui::DragValue::new(&mut l.ms).range(1..=10_000);
                    ui.put(at(ui, 32., 110., 17., 134.), value);
                    let place = at(ui, 56., 14., 17., 90.);
                    label(ui, place, Align2::LEFT_CENTER, "Curve");
                    let name = usual::SHAPES
                        .iter()
                        .find(|(shape, _)| *shape == l.shape)
                        .unwrap()
                        .1;
                    let field =
                        tracks::field(ui, at(ui, 56., 110., 17., 134.), "Curve", name, true);
                    window::choices(&field, |ui| {
                        for (shape, name) in usual::SHAPES {
                            ui.selectable_value(&mut l.shape, shape, name);
                        }
                    });
                    if press(ui, at(ui, 92., 168., 17., 78.), "OK", true) || ok || done {
                        l.settings = false;
                    }
                    (ok, done) = (false, false);
                }),
                Dialog::Loop(l) => sized(ui, 157., 319., |ui| {
                    for (top, wide, how, name) in [
                        (18., 125., How::Count, "Number of Loops"),
                        (40., 125., How::Length, "Loop Length"),
                        (
                            63.,
                            283.,
                            How::Next,
                            "Loop Until End of Session or Next Clip",
                        ),
                    ] {
                        let name = RichText::new(name).size(11.);
                        let place = at(ui, top, 19., 18., wide);
                        let radio = skin::Radio::new(l.how == how, name);
                        if ui.scope(|ui| left(ui, place, radio)).inner.clicked() {
                            l.how = how;
                        }
                    }
                    let value = egui::DragValue::new(&mut l.count).range(1..=5_000);
                    let edit = ui.put(at(ui, 19., 150., 17., 150.), value);
                    if edit.changed() || edit.gained_focus() {
                        l.how = How::Count;
                    }
                    let hint = rulers::show_length(l.units, 0, 0, &bars);
                    let value = egui::TextEdit::singleline(&mut l.length)
                        .text_color(NUMBER)
                        .font(FontId::proportional(11.))
                        .hint_text(hint);
                    let edit = ui.put(at(ui, 41., 150., 17., 150.), value);
                    if edit.changed() || edit.gained_focus() {
                        l.how = How::Length;
                    }
                    let name = RichText::new("Enable Crossfade").size(11.);
                    let place = at(ui, 86., 18., 18., 125.);
                    left(ui, place, egui::Checkbox::new(&mut l.fade, name));
                    let button = egui::Button::new(RichText::new("Settings…").size(11.));
                    let place = at(ui, 86., 150., 17., 150.);
                    let button = ui.add_enabled_ui(l.fade, |ui| ui.put(place, button));
                    if button.inner.clicked() {
                        l.settings = true;
                    }
                    done |= press(ui, at(ui, 128., 144., 17., 78.), "Cancel", false);
                    ok |= press(ui, at(ui, 128., 229., 17., 78.), "OK", true);
                }),
                Dialog::Elastic(own) => sized(ui, 132., 280., |ui| {
                    let place = at(ui, 8., 16., 88., 248.);
                    ui.scope_builder(egui::UiBuilder::new().max_rect(place), |ui| own.show(ui));
                    done |= press(ui, at(ui, 106., 104., 17., 78.), "Cancel", false);
                    ok |= press(ui, at(ui, 106., 189., 17., 78.), "OK", true);
                }),
                Dialog::Realign(_, _, stay) => sized(ui, 106., 300., |ui| {
                    let place = at(ui, 8., 16., 17., 268.);
                    label(
                        ui,
                        place,
                        Align2::LEFT_CENTER,
                        "MIDI and instrument tracks:",
                    );
                    let place = at(ui, 28., 16., 44., 268.);
                    ui.scope_builder(egui::UiBuilder::new().max_rect(place), |ui| {
                        skin::radio_value(ui, stay, true, "Preserve Sample Position (Don't Move)");
                        skin::radio_value(ui, stay, false, "Preserve Tick Position (Move)");
                    });
                    done |= press(ui, at(ui, 80., 124., 17., 78.), "Cancel", false);
                    ok |= press(ui, at(ui, 80., 209., 17., 78.), "OK", true);
                }),
                Dialog::Unloop => sized(ui, 106., 346., |ui| {
                    let place = at(ui, 14., 16., 17., 316.);
                    label(
                        ui,
                        place,
                        Align2::LEFT_CENTER,
                        "Remove all loops but the first, or flatten",
                    );
                    let place = at(ui, 32., 16., 17., 316.);
                    label(ui, place, Align2::LEFT_CENTER, "them into single clips?");
                    done |= press(ui, at(ui, 74., 16., 20., 90.), "Cancel", false);
                    flatten = press(ui, at(ui, 75., 144., 20., 90.), "Flatten", false);
                    ok |= press(ui, at(ui, 70., 242., 28., 98.), "Remove", true);
                }),
                Dialog::Rename { left: rest, .. } => sized(ui, 154., 316., |ui| {
                    if let Some(((track, clip), name)) = rest.last_mut() {
                        rename_fields(ui, name, (*track, *clip));
                    }
                    done |= press(ui, at(ui, 126., 140., 17., 78.), "Cancel", false);
                    ok |= press(ui, at(ui, 126., 225., 17., 78.), "OK", true);
                }),
            }
        });
        if let Some((i, slot)) = save_crossfade {
            self.preferences.crossfades[i] = Some(slot);
            if let Err(e) =
                self.preferences
                    .save("crossfades", &(i + 1).to_string(), serde_json::json!(slot))
            {
                self.status = format!("Error · crossfade preset will not survive restart: {e}");
            }
        }
        if done {
            return;
        }
        if flatten {
            self.action(Action::Command(Command::Unloop(Unloop::Flatten)));
            return;
        }
        if !ok {
            self.editing.dialog = Some(dialog);
            return;
        }
        let command = match dialog {
            Dialog::Locked(edit) => return self.allow(*edit),
            Dialog::Beat(ask) => return self.identify(ask),
            Dialog::FilmPosition { sample, text } => {
                if let Some(film) =
                    Film::read(&text).and_then(|v| bars.film.redefined(sample, bars.rate(), v))
                {
                    self.set_film(film);
                } else {
                    self.editing.dialog = Some(Dialog::FilmPosition { sample, text });
                    self.status = "Error · Enter feet and frames from 00 to 15".into();
                }
                return;
            }
            Dialog::Number(from, to) => Command::Renumber(from, to),
            Dialog::Trigger { at, place } => return self.set_trigger(at, place),
            Dialog::NewAux(i, slot, name) => {
                if let Err(e) = self.rewire(mix::Wire::NewAux(i, slot, Some(name.clone()))) {
                    self.status = format!("Error · {e}");
                    self.editing.dialog = Some(Dialog::NewAux(i, slot, name));
                }
                return;
            }
            Dialog::CopySend(options) => {
                if let Err(e) = self.copy_mix(options) {
                    self.status = format!("Error · {e}");
                    self.editing.dialog = Some(Dialog::CopySend(options));
                }
                return;
            }
            Dialog::Crossfade(FadePreset(shape, batch, outgoing)) => {
                return self.action(Action::Crossfade {
                    batch,
                    shape,
                    outgoing,
                });
            }
            Dialog::Space(gap) => Command::Space(gap),
            Dialog::Repeat(times) => Command::Repeat(times),
            Dialog::Grid(ms) => Command::SeparateOnGrid(ms),
            Dialog::Transients(ms) => return self.separate_at_transients(ms),
            Dialog::Unloop => Command::Unloop(Unloop::Remove),
            Dialog::Elastic(own) => return self.set_properties(&own),
            Dialog::Realign(marks, meter, stay) => Command::MarkBeats(marks, meter, stay),
            Dialog::Shift(mut shift) => {
                if let Err(e) = shift.settle(&bars) {
                    self.status = format!("Error · {e}");
                    self.editing.dialog = Some(Dialog::Shift(shift));
                    return;
                }
                let by = i64::try_from(shift.frames).unwrap_or(i64::MAX);
                Command::Shift(if shift.later { by } else { -by })
            }
            Dialog::Loop(l) => {
                let to = match l.how {
                    How::Count => LoopTo::Count(l.count),
                    How::Next => LoopTo::Next,
                    How::Length => match loop_length(&l, &bars) {
                        Some(to) => to,
                        None => {
                            self.status =
                                "Error · type the loop length as the counter shows it".into();
                            self.editing.dialog = Some(Dialog::Loop(l));
                            return;
                        }
                    },
                };
                Command::Loop(to, l.fade.then(|| (self.frames_of(l.ms), l.shape)))
            }
            Dialog::Rename {
                mut left,
                mut named,
            } => {
                named.extend(left.pop());
                if named.last().is_some_and(|n| n.1.trim().is_empty()) {
                    self.status = "Error · type a name for the clip".into();
                    left.extend(named.pop());
                    self.editing.dialog = Some(Dialog::Rename { left, named });
                    return;
                }
                if !left.is_empty() {
                    self.editing.dialog = Some(Dialog::Rename { left, named });
                    return;
                }
                Command::Rename(named)
            }
        };
        self.action(Action::Command(command));
    }
}
/// Give the keyboard to the first field of a dialog that just opened.
pub(super) fn first(ui: &egui::Ui, edit: &egui::Response) {
    if ui.memory(|m| m.focused().is_none()) && !ui.input(|i| i.key_pressed(Key::Enter)) {
        edit.request_focus();
    }
}
/// A widget at the left of its place rather than in the middle.
pub(super) fn left(ui: &mut egui::Ui, place: Rect, widget: impl egui::Widget) -> egui::Response {
    let layout = egui::Layout::left_to_right(egui::Align::Center);
    let part = egui::UiBuilder::new().max_rect(place).layout(layout);
    ui.scope_builder(part, |ui| ui.add(widget)).inner
}
fn rename_fields(ui: &mut egui::Ui, name: &mut String, clip: (usize, usize)) {
    let place = at(ui, 19., 19., 17., 183.);
    label(ui, place, Align2::LEFT_CENTER, "Name the clip:");
    let edit = egui::TextEdit::singleline(name)
        .id_salt(clip)
        .font(FontId::proportional(11.));
    let edit = ui.put(at(ui, 39., 20., 17., 276.), edit);
    first(ui, &edit);
    for (top, on, name) in [
        (64., true, "Name clip only"),
        (83., false, "Name clip and disk file"),
    ] {
        let place = at(ui, top, 20., 18., 248.);
        let radio = skin::Radio::new(on, RichText::new(name).size(11.));
        // Recordings keep their names on disk.
        ui.add_enabled_ui(on, |ui| left(ui, place, radio));
    }
}
fn loop_length(l: &Loop, bars: &Bars) -> Option<LoopTo> {
    // Frames can differ by a sample, so each clip counts its own.
    if l.units == Units::Feet {
        return u64::try_from(Film::read(&l.length)?).ok().map(LoopTo::Film);
    }
    if l.units == Units::Timecode {
        return bars.code.rate.read(&l.length).map(LoopTo::Timecode);
    }
    read_length(l.units, &l.length, l.from, true, bars).map(LoopTo::Length)
}
impl Shift {
    /// Takes over what was typed last.
    fn settle(&mut self, bars: &Bars) -> Result<()> {
        let Some((units, typed)) = &self.typed else {
            return Ok(());
        };
        let read = read_length(*units, typed, self.from, self.later, bars);
        self.frames = read.ok_or("type the amount as the counter shows it")?;
        self.read = self.typed.take();
        Ok(())
    }
    /// The same amount the other way, where frames and bars can have another
    /// length. If there is no room for it, OK says so.
    fn turn(&mut self, later: bool, bars: &Bars) {
        let _ = self.settle(bars);
        self.later = later;
        if self.typed.is_none() {
            self.typed = self.read.take();
        }
        let _ = self.settle(bars);
    }
    fn written(&self, units: Units, bars: &Bars) -> String {
        let (from, by) = (self.from, self.frames);
        match self.later {
            true => rulers::show_length(units, from, from.saturating_add(by), bars),
            false => rulers::show_length(units, from.saturating_sub(by), from, bars),
        }
    }
}
fn shift_fields(ui: &mut egui::Ui, shift: &mut Shift, bars: &Bars) {
    let place = at(ui, 28., 0., 16., 45.);
    label(ui, place, Align2::RIGHT_CENTER, "Shift");
    for (top, later, name) in [(18., false, "Earlier"), (39., true, "Later")] {
        let radio = skin::Radio::new(shift.later == later, RichText::new(name).size(11.));
        let place = at(ui, top, 50., 17., 66.);
        if left(ui, place, radio).clicked() && shift.later != later {
            shift.turn(later, bars);
        }
    }
    let place = at(ui, 28., 118., 16., 39.);
    label(ui, place, Align2::LEFT_CENTER, "By:");
    for (n, (units, name)) in Units::ALL.into_iter().enumerate() {
        let top = 68. + 24. * n as f32;
        let place = at(ui, top, 7., 20., 118.);
        label(ui, place, Align2::RIGHT_CENTER, name);
        let place = at(ui, top, 130., 17., 96.);
        let held = shift.typed.as_ref().filter(|t| t.0 == units);
        let mut text = held.map_or_else(|| shift.written(units, bars), |t| t.1.clone());
        let readable =
            held.is_none() || read_length(units, &text, shift.from, shift.later, bars).is_some();
        let edit = egui::TextEdit::singleline(&mut text)
            .id_salt(name)
            .text_color(if readable { NUMBER } else { RED })
            .font(FontId::proportional(11.));
        let edit = ui.put(place, edit);
        if units == Units::Bars {
            first(ui, &edit);
        }
        if edit.changed() {
            if let Some(frames) = read_length(units, &text, shift.from, shift.later, bars) {
                shift.frames = frames;
            }
            shift.typed = Some((units, text));
        } else if edit.lost_focus() {
            // What cannot be read stays, and OK says so.
            let _ = shift.settle(bars);
        }
    }
    let name = RichText::new("Use Subframes").size(11.);
    let place = at(ui, 193., 17., 17., 132.);
    let mut off = false;
    ui.add_enabled_ui(false, |ui| {
        left(ui, place, egui::Checkbox::new(&mut off, name));
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_shift_keeps_its_amount_when_it_turns_around() {
        let (mut doc, score) = (blank(), Default::default());
        let rates = brotools_engine::timecode::Rate::ALL;
        doc.timecode.rate = rates.into_iter().find(|r| r.1 == "29.97").unwrap().0;
        let bars = Bars::new(&doc, &score);
        let mut shift = Shift {
            later: true,
            frames: 0,
            from: 4_805,
            typed: Some((Units::Timecode, "00:00:00:01".into())),
            read: None,
        };
        for (later, frames) in [(false, 1_601), (true, 1_602), (false, 1_601)] {
            shift.turn(later, &bars);
            assert_eq!((shift.frames, shift.typed.is_none()), (frames, true));
        }
        // There are only three frames ahead of it.
        shift.turn(true, &bars);
        shift.typed = Some((Units::Timecode, "00:00:00:09".into()));
        shift.turn(false, &bars);
        assert!(shift.settle(&bars).is_err());
        shift.turn(true, &bars);
        assert!(shift.typed.is_none());
        assert_eq!(bars.code.show(4_805 + shift.frames, 48_000), "00:00:00:12");
    }
    #[test]
    fn lengths_are_read_as_they_are_written() {
        let (doc, score) = (blank(), Default::default());
        let bars = Bars::new(&doc, &score);
        for frames in [0, 25, 24_000, 96_000, 123_456] {
            for (units, _) in Units::ALL {
                for later in [true, false] {
                    let from = 960_000;
                    let (a, b) = match later {
                        true => (from, from + frames),
                        false => (from - frames, from),
                    };
                    let text = rulers::show_length(units, a, b, &bars);
                    let read = read_length(units, &text, from, later, &bars).unwrap();
                    // The default clocks run at 30 fps and 24 film frames per second.
                    let most = match units {
                        Units::Timecode => 1_600,
                        Units::Feet => 2_000,
                        _ => 50,
                    };
                    assert!(read.abs_diff(frames) < most, "{text}: {read} for {frames}");
                }
            }
        }
        let read = |units, text| read_length(units, text, 0, true, &bars);
        assert_eq!(read(Units::Feet, "1+01"), Some(34_000));
        assert_eq!(read(Units::Feet, "-0+01"), None);
        assert_eq!(read(Units::Feet, "0+16"), None);
        assert_eq!(read(Units::Bars, "1"), Some(96_000));
        assert_eq!(read(Units::Minutes, "1:00.5"), Some(60 * 48_000 + 24_000));
        assert_eq!(read(Units::Minutes, "2"), Some(96_000));
        for bad in ["", "x", "1:x", "1.é", "1|2|3|4"] {
            assert_eq!(read(Units::Minutes, bad), None, "{bad}");
        }
        assert_eq!(read_length(Units::Bars, "1", 10, false, &bars), None);
    }
}
