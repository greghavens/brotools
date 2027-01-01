//! I/O Setup: outputs on one page, buses on the other. Everything that is done
//! there commits as a single undo step.
use super::*;
use brotools_engine::{Layout, Listen, Pan, PanDepth, Send as BusSend, Track};

/// Both sides where they came from.
pub(super) fn wide(depth: PanDepth) -> Pan {
    Pan {
        left: -1.,
        right: Some(1.),
        center: depth.decibels(),
    }
}

pub(super) struct Editor {
    pub draft: Session,
    /// The outputs as they are typed. They reach the draft when their page is left.
    pub outputs: paths::Outputs,
    inputs: equipment::Paths,
    inserts: equipment::Paths,
    pub page: Page,
    name: String,
    pub error: String,
    /// What new sends are like.
    usual: usual::Usual,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Page {
    Input,
    Output,
    Bus,
    Insert,
}

/// A text at the left of a column that is as wide in every row.
fn column(ui: &mut egui::Ui, wide: f32, text: RichText) -> egui::Response {
    let layout = egui::Layout::left_to_right(egui::Align::Center);
    let place = ui.allocate_ui_with_layout(vec2(wide, 22.), layout, |ui| {
        ui.set_min_width(wide);
        ui.add(egui::Label::new(text).truncate())
    });
    place.inner
}
impl Studio {
    pub(super) fn open_routes(&mut self, page: Page) {
        if let Some(doc) = &self.doc {
            let mut editor = Editor::new(doc.clone(), page);
            editor.usual = self.preferences.usual;
            self.routes = Some(editor);
            self.count_channels(page);
        }
    }
    /// Looks for the channels of the interface for the page with the outputs.
    fn count_channels(&mut self, page: Page) {
        // A scan may open devices, which no recording should notice.
        let quiet = self.tape.live.is_none();
        if page != Page::Bus && quiet && self.io.width(page == Page::Input).is_none() {
            self.io.scan();
        }
    }
    pub(super) fn routes_changed(&self) -> bool {
        self.routes
            .as_ref()
            .is_some_and(|r| Some(&r.draft) != self.doc.as_ref() || r.is_open())
    }
    pub(super) fn routing_window(&mut self, ctx: &egui::Context) {
        let Some(mut editor) = self.routes.take() else {
            return;
        };
        let mut cancel = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let mut apply = false;
        let before = editor.page;
        let main = self.io.output_pick.unwrap_or(audio_io::Pick::MAIN);
        let [wide, ins] = [false, true].map(|input| self.io.width(input));
        let both = wide.zip(ins).map(|(a, b)| a.min(b));
        egui::Modal::new("mix-routing".into()).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 110.).clamp(650., 960.));
            ui.horizontal(|ui| {
                ui.heading("I/O Setup");
                ui.separator();
                let mut page = editor.page;
                for (to, name) in [
                    (Page::Input, "Input"),
                    (Page::Output, "Output"),
                    (Page::Bus, "Bus"),
                    (Page::Insert, "Insert"),
                ] {
                    ui.selectable_value(&mut page, to, name);
                }
                if page != editor.page {
                    editor.turn_to(page);
                }
                ui.separator();
                match editor.page {
                    Page::Output => {
                        let wide = wide.unwrap_or(0);
                        return editor.outputs.buttons(ui, &editor.draft, main, wide);
                    }
                    Page::Input => return editor.inputs.buttons(ui, main, ins.unwrap_or(0)),
                    Page::Insert => return editor.inserts.buttons(ui, main, both.unwrap_or(0)),
                    Page::Bus => {}
                }
                let field =
                    ui.add(egui::TextEdit::singleline(&mut editor.name).hint_text("New bus name"));
                if ui.button("+ Auxiliary").clicked()
                    || (field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)))
                {
                    editor.add_aux();
                }
            });
            ui.label(match editor.page {
                Page::Output => {
                    "Click the grid to choose the channels of an output. Apply stops playback."
                }
                Page::Input => "Click the grid to choose the channels of an input. Its name shows where inputs are chosen.",
                Page::Insert => "Audio goes to your equipment on these outputs, and comes back on the inputs with the same numbers.",
                Page::Bus => "Pre bypasses gain, pan and automation. Apply stops playback.",
            });
            ui.separator();
            // At once as high as it needs to be, so that Apply does not slide away.
            let high = (ctx.content_rect().height() - 240.).max(150.);
            egui::ScrollArea::vertical()
                .max_height(high)
                .min_scrolled_height(high)
                .show(ui, |ui| match editor.page {
                    Page::Output => {
                        editor.solo_path(ui);
                    editor.audition_path(ui);
                        editor.outputs.grid(ui, main, wide);
                    }
                    Page::Bus => editor.strips(ui),
                    Page::Input => editor.inputs.grid(ui, ins),
                    Page::Insert => editor.inserts.grid(ui, both),
                });
            ui.separator();
            if let Some(text) = editor.outputs.warning(&editor.draft) {
                ui.colored_label(C::LIGHT_RED, text);
            }
            if let Some(text) = editor.inserts.warning(&editor.draft, main) {
                ui.colored_label(C::LIGHT_RED, text);
            }
            ui.horizontal(|ui| {
                apply = ui.button("Apply").clicked();
                cancel |= ui.button("Cancel").clicked();
                ui.colored_label(C::LIGHT_RED, &editor.error);
            });
        });
        if cancel {
            return;
        }
        if editor.page != before {
            self.count_channels(editor.page);
        }
        if apply && editor.settle() {
            if self.doc.as_ref() == Some(&editor.draft) {
                return;
            }
            let Some(before) = self.doc.clone() else {
                return;
            };
            match self.refresh(editor.draft.clone(), self.path.clone(), self.pool.clone()) {
                Ok(()) => {
                    self.history.record(before);
                    self.status = "I/O Setup applied".into();
                    return;
                }
                Err(e) => editor.error = e.to_string(),
            }
        }
        self.routes = Some(editor);
    }
}

/// Two channels for a bus, or more.
fn format(ui: &mut egui::Ui, wide: &mut Option<Layout>) {
    egui::ComboBox::from_id_salt("bus format")
        .width(64.)
        .selected_text(wide.map_or("Stereo", Layout::name))
        .show_ui(ui, |ui| {
            ui.selectable_value(wide, None, "Stereo");
            for (layout, name) in Layout::ALL {
                ui.selectable_value(wide, Some(layout), name);
            }
        });
}
impl Editor {
    fn new(draft: Session, page: Page) -> Self {
        Self {
            outputs: paths::Outputs::of(&draft),
            inputs: equipment::Paths::of(&draft.grouping.hardware.inputs, false),
            inserts: equipment::Paths::of(&draft.grouping.hardware.inserts, true),
            draft,
            page,
            name: String::new(),
            error: String::new(),
            usual: Default::default(),
        }
    }
    fn audition_path(&mut self, ui: &mut egui::Ui) {
        let path = &mut self.draft.grouping.audition;
        ui.horizontal(|ui| {
            ui.label("Audition Path");
            egui::ComboBox::from_id_salt("audition path")
                .selected_text(path.as_deref().unwrap_or(Listen::MASTER))
                .show_ui(ui, |ui| {
                    ui.selectable_value(path, None, Listen::MASTER);
                    for out in self.draft.outputs.iter().filter(|o| o.wide.is_none()) {
                        ui.selectable_value(path, Some(out.name.clone()), &out.name);
                    }
                });
        });
    }
    /// Where soloed tracks go in the modes AFL and PFL.
    fn solo_path(&mut self, ui: &mut egui::Ui) {
        let path = &mut self.draft.grouping.listen.path;
        let all = self.draft.outputs.iter().map(|o| o.name.clone());
        let all = std::iter::once(Listen::MASTER.to_owned()).chain(all);
        ui.horizontal(|ui| {
            ui.label("AFL/PFL Path");
            let shown = path.clone().unwrap_or_else(|| "None".into());
            egui::ComboBox::from_id_salt("solo path")
                .selected_text(shown)
                .show_ui(ui, |ui| {
                    ui.selectable_value(path, None, "None");
                    for name in all {
                        ui.selectable_value(path, Some(name.clone()), name);
                    }
                });
        });
    }
    /// Has the draft take the outputs, or says why it cannot.
    fn settle(&mut self) -> bool {
        self.error.clear();
        let done = self.outputs.settle(&mut self.draft);
        match done.and_then(|()| self.settle_paths()) {
            Ok(()) => true,
            Err(e) => {
                self.error = e.to_string();
                false
            }
        }
    }
    /// Something was typed that the draft does not have yet.
    fn is_open(&self) -> bool {
        let own = &self.draft.grouping.hardware;
        let paths = self.inputs.changed(&own.inputs) || self.inserts.changed(&own.inserts);
        paths || self.outputs.changed(&self.draft)
    }
    fn settle_paths(&mut self) -> Result<()> {
        let inputs = self.inputs.tidy().into_iter().map(|(_, p)| p).collect();
        self.draft.set_hardware(inputs, self.inserts.tidy())?;
        let own = &self.draft.grouping.hardware;
        self.inputs = equipment::Paths::of(&own.inputs, false);
        self.inserts = equipment::Paths::of(&own.inserts, true);
        Ok(())
    }
    fn turn_to(&mut self, page: Page) {
        if self.settle() {
            self.page = page;
        }
    }
    fn add_aux(&mut self) {
        let name = self.name.trim();
        if name.is_empty()
            || name.eq_ignore_ascii_case("master")
            || self
                .draft
                .tracks
                .iter()
                .any(|t| t.routing.auxiliary && t.name == name)
            || self.draft.outputs.iter().any(|o| o.name == name)
        {
            self.error = "Choose a unique bus name other than Master".into();
            return;
        }
        self.draft.tracks.push(Track::auxiliary(name.into()));
        self.name.clear();
        self.error.clear();
    }
    fn turn(&mut self, (i, n): (usize, usize), send: BusSend) {
        // The same click may have removed it.
        let known = n < self.draft.tracks[i].routing.sends.len();
        if known && let Err(e) = groups::set_send(&mut self.draft, i, n, send) {
            self.error = e.to_string();
        }
    }
    fn strips(&mut self, ui: &mut egui::Ui) {
        let paths = paths::Names::of(&self.draft);
        let (mut remove, mut turned) = (None, None);
        let depth = self.draft.pan_depth;
        // Playlists that are not showing have no strip.
        let strips = self.draft.tracks.iter_mut().enumerate();
        // Those of Master Faders are in the mixer.
        let strips = strips.filter(|(_, t)| !t.props.aside && !t.is_master());
        for (number, (i, t)) in (1..).zip(strips) {
            ui.push_id(i, |ui| {
                let own = t.routing.auxiliary.then(|| t.name.clone());
                let possible = || paths.all().filter(|name| own.as_ref() != Some(*name));
                ui.horizontal(|ui| {
                    let ink = if t.routing.auxiliary { ACCENT } else { DIM };
                    let kind = if t.routing.auxiliary {
                        "AUX"
                    } else if t.midi.is_some() {
                        "MIDI"
                    } else {
                        "AUDIO"
                    };
                    column(ui, 24., RichText::new(format!("{number:02}")).color(ink));
                    column(ui, 44., RichText::new(kind).color(ink));
                    column(ui, 150., RichText::new(&t.name)).on_hover_text(&t.name);
                    ui.label("Output");
                    egui::ComboBox::from_id_salt("output")
                        .width(135.)
                        .selected_text(t.routing.output.as_deref().unwrap_or("Master"))
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut t.routing.output, None, "Master");
                            for name in possible() {
                                ui.selectable_value(
                                    &mut t.routing.output,
                                    Some(name.clone()),
                                    name,
                                );
                            }
                        });
                    if t.routing.auxiliary {
                        format(ui, &mut t.routing.wide);
                    }
                    let mut own = t.pan.is_some();
                    if ui
                        .checkbox(&mut own, "Pan each side")
                        .on_hover_text("Places left and right on their own. Resets the pan.")
                        .changed()
                    {
                        t.balance = 0.;
                        t.pan = own.then(|| wide(depth));
                        if let Some(still) = &mut t.props.automation.still {
                            still.pan = t.pan;
                        }
                        t.pan_points = Default::default();
                    }
                    if let Some(name) = possible().next()
                        && ui.button("+ Send").clicked()
                    {
                        let send = self.usual.send(t, depth, name.clone());
                        t.routing.sends.push(send);
                    }
                    if t.routing.auxiliary && ui.button("Remove").clicked() {
                        remove = Some(i);
                    }
                });
                let mut drop_send = None;
                // A send starts where its track sits.
                let place = t.pan.unwrap_or(wide(depth));
                for (index, send) in t.routing.sends.iter_mut().enumerate() {
                    let now = groups::resting(send);
                    let mut next = now.clone();
                    ui.horizontal(|ui| {
                        ui.add_space(38.);
                        ui.colored_label(DIM, format!("Send {}", index + 1));
                        egui::ComboBox::from_id_salt(("send", index))
                            .width(120.)
                            .selected_text(&send.bus)
                            .show_ui(ui, |ui| {
                                for name in possible() {
                                    ui.selectable_value(&mut send.bus, name.clone(), name);
                                }
                            });
                        ui.add(
                            egui::Slider::new(&mut next.gain, 0.0..=4.0)
                                .text("Gain")
                                .fixed_decimals(3)
                                .clamping(egui::SliderClamping::Edits),
                        );
                        ui.checkbox(&mut send.pre_fader, "Pre");
                        let mut own = send.pan.is_some();
                        if ui
                            .checkbox(&mut own, "Own pan")
                            .on_hover_text("Off follows the track after the fader")
                            .changed()
                        {
                            send.pan = own.then_some(place);
                            if let Some(still) = &mut send.still {
                                still.pan = send.pan;
                            }
                            send.pan_points = Default::default();
                        }
                        if let Some(pan) = next.pan.as_mut().filter(|_| send.pan.is_some()) {
                            pan_dials(ui, pan, send.moving_sides());
                        }
                        let moving = !send.gain_points.is_empty() || !send.pan_points.is_empty();
                        if moving
                            && ui
                                .button("Clear moves")
                                .on_hover_text("Removes the automation of this send")
                                .clicked()
                        {
                            send.gain_points = Default::default();
                            send.pan_points = Default::default();
                        }
                        if ui.button("Remove").clicked() {
                            drop_send = Some(index);
                        }
                    });
                    let still = next.pan.is_none() || send.pan.is_none() || next.pan == now.pan;
                    if next.gain != now.gain || !still {
                        let (gain, pan) = (next.gain, if still { now.pan } else { next.pan });
                        turned = Some((
                            (i, index),
                            BusSend {
                                gain,
                                pan,
                                ..send.clone()
                            },
                        ));
                    }
                }
                if let Some(index) = drop_send {
                    t.remove_send(index);
                }
                ui.separator();
            });
        }
        // Levels and pans move their group.
        if let Some((at, send)) = turned {
            self.turn(at, send);
        }
        if let Some(i) = remove {
            let name = &self.draft.tracks[i].name;
            if self.draft.tracks.iter().any(|t| {
                t.routing.output.as_ref() == Some(name)
                    || t.routing.sends.iter().any(|s| s.bus == *name)
            }) {
                self.error = "Disconnect outputs and sends to this bus first".into();
            } else {
                self.draft.tracks.remove(i);
                self.draft.end_masters();
                self.error.clear();
            }
        }
    }
}

#[test]
fn sends_move_their_group_here_too() {
    use brotools_engine::{Attribute, Group};
    let mut draft = blank();
    for name in ["A", "B", "Bus"] {
        let mut track = Track::auxiliary(name.into());
        if name != "Bus" {
            track.routing.sends.push(BusSend {
                bus: "Bus".into(),
                gain: 1.,
                ..Default::default()
            });
        }
        draft.tracks.push(track);
    }
    let mut group = Group::new(1, "G");
    group.attributes = Some([Attribute::SendLevel(0)].into());
    draft.put_group(group, &[0, 1].into(), None, true).unwrap();
    let mut editor = Editor::new(draft, Page::Bus);
    let mut send = editor.draft.tracks[0].routing.sends[0].clone();
    send.gain = 0.5;
    editor.turn((0, 0), send);
    let gain = |i: usize| editor.draft.tracks[i].routing.sends[0].gain;
    assert_eq!((gain(0), gain(1), editor.error.as_str()), (0.5, 0.5, ""));
}
