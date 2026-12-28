//! Track inserts. Knob moves reach a running player directly. Changes to the
//! chain itself prepare the session again, which stops playback.
use super::*;
use brotools_engine::plugins::{CATALOG, Insert, MAX_INSERTS, Param, Spec, spec};

#[derive(Default)]
pub(super) struct Rack {
    track: usize,
    slot: usize,
    /// Deepest recent gain reduction, falling back between updates.
    meter: f32,
    /// The running processor the meter belongs to.
    source: usize,
}
impl Rack {
    fn listen(&mut self, live: Option<&brotools_engine::plugins::Live>) {
        let fresh = live.map_or(0., |l| l.take_reduction());
        let source = live.map_or(0, |l| std::ptr::from_ref(l) as usize);
        if source == self.source {
            self.meter = fresh.min(self.meter * 0.9);
        } else {
            // What this slot collected while nobody watched is old news.
            self.source = source;
            self.meter = 0.;
        }
    }
    pub(super) fn track(&self) -> usize {
        self.track
    }
}
/// A change to the chain, as opposed to a change of one control.
enum Change {
    Add(&'static str),
    Remove(usize),
    Swap(usize, usize),
    Key(usize, Option<String>),
    Structural(usize, &'static Param, f32),
    Reset(usize),
}

impl Studio {
    pub(super) fn open_rack(&mut self, track: usize) {
        self.open_rack_at(track, 0);
    }
    pub(super) fn open_rack_at(&mut self, track: usize, slot: usize) {
        self.rack = Some(Rack {
            track,
            slot,
            ..Rack::default()
        });
    }
    pub(super) fn update_inserts(&self) {
        if let (Some(play), Some(doc)) = (&self.playback, &self.doc) {
            for (track, live) in doc.tracks.iter().zip(play.inserts.iter()) {
                for (insert, live) in track.inserts.iter().zip(live) {
                    if let Some(live) = live {
                        live.update(insert);
                    }
                }
            }
        }
    }
    fn change_chain(&mut self, track: usize, change: Change) -> Result<()> {
        self.commit_pending_mix();
        let before = self.doc.clone().ok_or("open a session")?;
        let mut next = before.clone();
        let list = &mut next.tracks[track].inserts;
        match change {
            Change::Add(id) => list.push(Insert::new(id)),
            Change::Remove(i) => {
                list.remove(i);
            }
            Change::Swap(a, b) => list.swap(a, b),
            Change::Key(i, key) => list[i].key = key,
            Change::Structural(i, p, value) => list[i].set(p, value),
            Change::Reset(i) => list[i].params.clear(),
        }
        // Keep the view where it was. A new session would reset it.
        let solo = self.solo;
        self.refresh(next, self.path.clone(), self.pool.clone())?;
        self.solo = solo;
        self.history.record(before);
        Ok(())
    }
    pub(super) fn plugins_window(&mut self, ctx: &egui::Context) {
        let Some(mut rack) = self.rack.take() else {
            return;
        };
        let Some(track) = self.doc.as_ref().and_then(|d| d.tracks.get(rack.track)) else {
            return;
        };
        let names = self
            .doc
            .iter()
            .flat_map(|d| &d.tracks)
            .filter(|t| t.name != track.name)
            .map(|t| t.name.clone())
            .collect::<Vec<_>>();
        let title = format!("Inserts · {}", track.name);
        let mut inserts = track.inserts.clone();
        rack.slot = rack.slot.min(inserts.len().saturating_sub(1));
        let playback = self.playback.as_ref();
        let mut open = true;
        let mut change = None;
        egui::Window::new(title)
            .id("plug-in rack".into())
            .open(&mut open)
            .default_pos([300., 170.])
            .default_width(700.)
            .resizable([true, true])
            .show(ctx, |ui| {
                ui.horizontal_top(|ui| {
                    ui.vertical(|ui| {
                        ui.set_width(190.);
                        chain(ui, &mut inserts, &mut rack.slot, &mut change);
                    });
                    // Selecting an insert above already decides whose meter shows.
                    let lane = playback.and_then(|p| p.inserts.get(rack.track));
                    rack.listen(lane.and_then(|l| l.get(rack.slot)?.as_deref()));
                    ui.separator();
                    ui.vertical(|ui| {
                        let slot = rack.slot;
                        match inserts.get_mut(slot) {
                            Some(insert) => {
                                editor(ui, insert, slot, rack.meter, &names, &mut change)
                            }
                            None => {
                                ui.label("Add a plug-in to start shaping this track.");
                            }
                        }
                    });
                });
            });
        if let Some(change) = change {
            let track = rack.track;
            if let Change::Add(_) = change {
                rack.slot = inserts.len();
            } else if let Change::Swap(_, to) = change {
                rack.slot = to;
            }
            self.status = match self.change_chain(track, change) {
                Ok(()) => "Inserts updated".into(),
                Err(e) => format!("Error · {e}"),
            };
        } else if let Some(doc) = &mut self.doc
            && doc.tracks[rack.track].inserts != inserts
        {
            // The undo step closes when the pointer is released.
            if self.mix_before.is_none() {
                self.mix_before = Some(doc.clone());
            }
            doc.tracks[rack.track].inserts = inserts;
            self.recovery.changed();
            self.update_inserts();
        }
        if open {
            self.rack = Some(rack);
        }
    }
}

fn chain(
    ui: &mut egui::Ui,
    inserts: &mut [Insert],
    selected: &mut usize,
    change: &mut Option<Change>,
) {
    let count = inserts.len();
    for (i, insert) in inserts.iter_mut().enumerate() {
        ui.horizontal(|ui| {
            let mut on = !insert.bypass;
            if ui
                .checkbox(&mut on, "")
                .on_hover_text("Active or bypassed")
                .changed()
            {
                insert.bypass = !on;
            }
            let missing = spec(&insert.plugin).is_none();
            let text = RichText::new(format!("{}  {}", i + 1, insert.title()));
            let text = if missing { text.color(DIM) } else { text };
            if ui.selectable_label(*selected == i, text).clicked() {
                *selected = i;
            }
        });
    }
    ui.add_space(6.);
    ui.add_enabled_ui(count < MAX_INSERTS, |ui| {
        ui.menu_button("+ Plug-in", |ui| {
            for s in CATALOG {
                if ui.button(s.name).clicked() {
                    *change = Some(Change::Add(s.id));
                    ui.close();
                }
            }
        });
    });
    if count > 0 {
        let at = *selected;
        ui.horizontal(|ui| {
            if ui.add_enabled(at > 0, egui::Button::new("Up")).clicked() {
                *change = Some(Change::Swap(at, at - 1));
            }
            if ui
                .add_enabled(at + 1 < count, egui::Button::new("Down"))
                .clicked()
            {
                *change = Some(Change::Swap(at, at + 1));
            }
            if ui.button("Remove").clicked() {
                *change = Some(Change::Remove(at));
            }
        });
    }
}

fn editor(
    ui: &mut egui::Ui,
    insert: &mut Insert,
    slot: usize,
    meter: f32,
    names: &[String],
    change: &mut Option<Change>,
) {
    let Some(s) = spec(&insert.plugin) else {
        ui.heading(insert.title());
        ui.label("This plug-in is not available here. Audio passes through unchanged, and its settings stay with the session.");
        return;
    };
    if let Some(art) = icons::panel(ui.ctx(), s.family) {
        // A band from the middle leaves the room to the controls.
        let band = Rect::from_min_max(pos2(0., 0.3), pos2(1., 0.78));
        ui.add(
            egui::Image::new(art)
                .uv(band)
                .maintain_aspect_ratio(false)
                .fit_to_exact_size(vec2(480., 72.)),
        );
    }
    ui.horizontal(|ui| {
        ui.heading(s.name);
        if let Some(c) = &insert.compatibility {
            ui.colored_label(DIM, format!("in place of {}", c.name));
        }
        if ui.button("Reset").clicked() {
            if s.params
                .iter()
                .any(|p| p.structural && insert.value(p) != p.default)
            {
                *change = Some(Change::Reset(slot));
            } else {
                insert.params.clear();
            }
        }
    });
    if s.family == "dynamics" {
        let depth = meter.abs();
        let fill = if depth < 0.05 {
            C::TRANSPARENT
        } else {
            C::from_rgb(250, 188, 109)
        };
        ui.horizontal(|ui| {
            ui.label("Gain reduction");
            ui.add(
                egui::ProgressBar::new((depth / 30.).min(1.))
                    .desired_width(260.)
                    .fill(fill),
            );
            ui.monospace(format!("{depth:.1} dB"));
        });
    }
    if s.keyed {
        key_input(ui, insert, slot, names, change);
    }
    egui::ScrollArea::vertical()
        .max_height(330.)
        .show(ui, |ui| controls(ui, s, insert, slot, change));
}

fn key_input(
    ui: &mut egui::Ui,
    insert: &Insert,
    slot: usize,
    names: &[String],
    change: &mut Option<Change>,
) {
    ui.horizontal(|ui| {
        ui.label("Key input");
        let mut key = insert.key.clone();
        egui::ComboBox::from_id_salt("key input")
            .selected_text(key.as_deref().unwrap_or("This track"))
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut key, None, "This track");
                for name in names {
                    ui.selectable_value(&mut key, Some(name.clone()), name);
                }
            });
        if key != insert.key {
            *change = Some(Change::Key(slot, key));
        }
    });
}

fn controls(
    ui: &mut egui::Ui,
    s: &'static Spec,
    insert: &mut Insert,
    slot: usize,
    change: &mut Option<Change>,
) {
    egui::Grid::new(("controls", s.id))
        .num_columns(2)
        .show(ui, |ui| {
            for p in s.params {
                ui.label(p.name);
                let old = insert.value(p);
                let mut value = old;
                match p.choices {
                    ["Off", "On"] => {
                        let mut on = value > 0.5;
                        if ui.checkbox(&mut on, "").changed() {
                            value = f32::from(on);
                        }
                    }
                    [] => {
                        ui.add(
                            egui::Slider::new(&mut value, p.min..=p.max)
                                .logarithmic(p.log)
                                .clamping(egui::SliderClamping::Edits)
                                .suffix(if p.unit.is_empty() {
                                    String::new()
                                } else {
                                    format!(" {}", p.unit)
                                }),
                        );
                    }
                    names => {
                        egui::ComboBox::from_id_salt(p.id)
                            .selected_text(names[(value as usize).min(names.len() - 1)])
                            .show_ui(ui, |ui| {
                                for (n, name) in names.iter().enumerate() {
                                    ui.selectable_value(&mut value, n as f32, *name);
                                }
                            });
                    }
                }
                if value != old {
                    if p.structural {
                        *change = Some(Change::Structural(slot, p, value));
                    } else {
                        insert.set(p, value);
                    }
                }
                ui.end_row();
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_processor_has_artwork() {
        for s in CATALOG {
            assert!(icons::panel_bytes(s.family).is_some(), "{}", s.id);
        }
    }
    #[test]
    fn chain_changes_undo_and_refuse_bad_keys() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("mix.brotools");
        let wav = dir.path().join("tone.wav");
        let mut w = hound::WavWriter::create(
            &wav,
            hound::WavSpec {
                channels: 1,
                sample_rate: 48_000,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            },
        )?;
        for n in 0..480i16 {
            w.write_sample(n)?;
        }
        w.finalize()?;
        let doc = Session::stems(&path, &[wav])?;
        let mut app = Studio::default();
        app.refresh(doc.clone(), path, MediaPool::default())?;
        app.change_chain(0, Change::Add("eq7"))?;
        app.change_chain(0, Change::Add("comp"))?;
        app.change_chain(0, Change::Swap(1, 0))?;
        let ids = |app: &Studio| {
            let list = &app.doc.as_ref().unwrap().tracks[0].inserts;
            list.iter().map(|i| i.plugin.clone()).collect::<Vec<_>>()
        };
        assert_eq!(ids(&app), ["comp", "eq7"]);
        let gone = Change::Key(0, Some("Missing".into()));
        assert!(app.change_chain(0, gone).is_err());
        assert_eq!(ids(&app), ["comp", "eq7"]);
        for _ in 0..3 {
            app.run(Action::Undo(false))?;
        }
        assert_eq!(app.doc.as_ref(), Some(&doc));
        app.run(Action::Undo(true))?;
        assert_eq!(ids(&app), ["eq7"]);
        Ok(())
    }
    #[test]
    fn the_window_closes_when_its_track_goes_away() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let track = |name: &str| brotools_engine::Track::auxiliary(name.into());
        let session = |names: &[&str]| Session {
            version: 1,
            sample_rate: 48_000,
            locations: vec![],
            minimum_frames: Some(100),
            tracks: names.iter().map(|n| track(n)).collect(),
        };
        let mut app = Studio::default();
        let path = dir.path().join("a.brotools");
        app.refresh(
            session(&["A", "B", "C"]),
            path.clone(),
            MediaPool::default(),
        )?;
        let mut check = |names: &[&str], path: PathBuf, stays: bool| -> Result<()> {
            app.open_rack(1);
            app.refresh(session(names), path, MediaPool::default())?;
            assert_eq!(app.rack.is_some(), stays, "{names:?}");
            Ok(())
        };
        check(&["A", "B", "C"], path.clone(), true)?;
        check(&["B", "C"], path.clone(), false)?;
        check(&["B", "C"], dir.path().join("b.brotools"), false)
    }
}
