//! Tempo changes are shared by all metrical tracks.
use super::*;
use brotools_engine::midi::TempoShape;
const SHAPES: [(Option<TempoShape>, &str); 5] = [
    (None, "Single event"),
    (Some(TempoShape::Linear), "Linear"),
    (Some(TempoShape::SCurve), "S-Curve"),
    (Some(TempoShape::Exponential), "Exponential"),
    (Some(TempoShape::Logarithmic), "Logarithmic"),
];

/// Use the span of the last eight presses, with no key repeats.
#[derive(Default)]
struct Taps(std::collections::VecDeque<f64>);
impl Taps {
    fn push(&mut self, now: f64) -> Option<f64> {
        if self
            .0
            .back()
            .is_some_and(|&last| now <= last || now - last > 12.)
        {
            self.0.clear();
        }
        if self.0.len() == 8 {
            self.0.pop_front();
        }
        self.0.push_back(now);
        if self.0.len() < 2 {
            return None;
        }
        let bpm = 60. * (self.0.len() - 1) as f64 / (now - self.0[0]);
        Some(bpm.clamp(5., 1000.))
    }
}

pub(super) struct Editor {
    taps: Option<Taps>,
    tick: u64,
    harmony: Option<brotools_engine::midi::Harmony>,
    bpm: f64,
    shape: Option<TempoShape>,
    end: u64,
    last: f64,
    intervals: u32,
    continuous: bool,
    end_typed: Option<times::Typing>,
    error: String,
    typed: Option<times::Typing>,
}

#[cfg(test)]
impl Editor {
    pub fn place(&mut self, tick: u64) {
        self.tick = tick;
    }
}
impl Studio {
    pub(super) fn conductor(&self) -> bool {
        self.doc
            .as_ref()
            .is_some_and(|doc| doc.manual_tempo().is_none())
    }
    pub(super) fn turn_conductor(&mut self) {
        let Some(doc) = &self.doc else { return };
        let to = self
            .conductor()
            .then_some(doc.grouping.manual_tempo.micros());
        if let Err(e) = self.change_tempo_mode(to)
            && !e.is::<elastic::Later>()
        {
            self.status = format!("Error · {e}");
        }
    }
    fn change_tempo_mode(&mut self, to: Option<u32>) -> Result<()> {
        if self.takes() || self.waiting() {
            return Err("Finish recording or countoff before changing tempo".into());
        }
        self.commit_pending_mix();
        let before = self.doc.clone().ok_or("Open a session")?;
        if to == before.manual_tempo() {
            return Ok(());
        }
        let mut next = before.clone();
        next.set_manual_tempo(to)?;
        self.refresh(next, self.path.clone(), self.pool.clone())?;
        self.history.record(before);
        self.status = match to {
            Some(value) => format!("Manual Tempo · {:.4} BPM", 60e6 / f64::from(value)),
            None => "Conductor · Following the tempo map".into(),
        };
        Ok(())
    }
    pub(super) fn open_manual(&mut self) {
        self.begin_tempo_editor();
        if let (Some(edit), Some(doc)) = (&mut self.tempo, &self.doc) {
            edit.taps = Some(Taps::default());
            edit.bpm = 60e6 / f64::from(doc.grouping.manual_tempo.micros());
        }
    }
    fn edit_manual(&mut self, ctx: &egui::Context, mut edit: Editor) {
        let mut apply = ctx.input(|i| i.key_pressed(egui::Key::Enter));
        let mut close = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let tapped = ctx.input(|i| {
            i.events.iter().any(|event| {
                matches!(event, egui::Event::Key {
                    key: egui::Key::T,
                    pressed: true,
                    repeat: false,
                    modifiers,
                    ..
                } if modifiers.is_none())
            })
        });
        egui::Modal::new("manual tempo".into()).show(ctx, |ui| {
            ui.set_width(330.);
            ui.heading("Manual Tempo");
            ui.label("Play at one tempo until you enable the Conductor. The tempo map stays in the session.");
            ui.horizontal(|ui| {
                ui.label("Quarter notes per minute");
                let field = egui::DragValue::new(&mut edit.bpm)
                    .range(5.0..=1000.)
                    .speed(0.1)
                    .fixed_decimals(4);
                ui.add(field);
            });
            let slider = egui::Slider::new(&mut edit.bpm, 5.0..=1000.)
                .logarithmic(true)
                .show_value(false);
            ui.add(slider);
            if let Some(taps) = &mut edit.taps
                && (ui.button("Tap Tempo  (T)").clicked() || tapped)
                && let Some(bpm) = taps.push(ctx.input(|i| i.time))
            {
                edit.bpm = bpm;
            }
            if !edit.error.is_empty() {
                ui.colored_label(C::LIGHT_RED, &edit.error);
            }
            ui.horizontal(|ui| {
                apply |= ui.button("Apply").clicked();
                close |= ui.button("Cancel").clicked();
            });
        });
        if close {
            return;
        }
        if apply {
            let micros = (60e6 / edit.bpm).round() as u32;
            match self.change_tempo_mode(Some(micros)) {
                Ok(()) => return,
                Err(e) if e.is::<elastic::Later>() => return,
                Err(e) => edit.error = e.to_string(),
            }
        }
        self.tempo = Some(edit);
    }
    pub(super) fn open_tempo(&mut self) {
        if let Some(doc) = &self.doc
            && let Err(e) = doc.require_conductor()
        {
            self.status = format!("Error · {e}");
            return;
        }
        self.begin_tempo_editor();
    }
    fn begin_tempo_editor(&mut self) {
        let Some(doc) = &self.doc else { return };
        let bars = rulers::Bars::new(doc, &self.score);
        let tick = bars.tick(self.insertion());
        let end = self
            .time_range()
            .map(|r| bars.tick(r.end))
            .filter(|&end| end > tick)
            .unwrap_or_else(|| bars.measure(tick).end);
        self.tempo = Some(Editor {
            taps: None,
            harmony: None,
            tick,
            bpm: 60_000_000. / f64::from(self.score.tempo_at_tick(tick)),
            shape: None,
            end,
            last: 60_000_000. / f64::from(self.score.tempo_at_tick(end)),
            intervals: 64,
            continuous: true,
            end_typed: None,
            error: String::new(),
            typed: None,
        });
    }

    pub(super) fn open_harmony(&mut self, chords: bool) {
        self.harmony_at(chords, None);
    }
    pub(super) fn harmony_at(&mut self, chords: bool, tick: Option<u64>) {
        use brotools_engine::midi::Harmony;
        self.begin_tempo_editor();
        if let (Some(edit), Some(doc)) = (&mut self.tempo, &self.doc) {
            if let Some(tick) = tick {
                edit.tick = tick;
            }
            let entries = doc.harmony(chords);
            let item = if chords {
                entries
                    .get(&edit.tick)
                    .cloned()
                    .unwrap_or_else(|| Harmony::Chord(String::new()))
            } else {
                entries
                    .range(..=edit.tick)
                    .next_back()
                    .map(|(_, h)| h.clone())
                    .unwrap_or(Harmony::Key {
                        sharps: 0,
                        minor: false,
                    })
            };
            edit.harmony = Some(item);
        }
    }
    fn edit_harmony(&mut self, ctx: &egui::Context, mut edit: Editor) {
        use brotools_engine::midi::Harmony;
        let Some(doc) = self.doc.as_ref() else { return };
        let Some(value) = edit.harmony.as_mut() else {
            return;
        };
        let chords = matches!(value, Harmony::Chord(_));
        let entries = doc.harmony(chords);
        let bars = rulers::Bars::new(doc, &self.score);
        let show = |units, tick| event_rows::show_place(units, tick, &bars);
        let mut cancel = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let mut change = None;
        egui::Modal::new("harmony events".into()).show(ctx, |ui| {
            ui.set_width(420.);
            ui.heading(if chords {
                "Chord Symbols"
            } else {
                "Key Signatures"
            });
            ui.horizontal(|ui| {
                ui.label("Start");
                let read = |units, text: &str| event_rows::read_place(units, text, &bars).ok();
                times::place_field(
                    ui,
                    &mut edit.tick,
                    &mut edit.typed,
                    (self.units, 1.),
                    show,
                    read,
                );
                if ui.button("Cursor").clicked() {
                    edit.tick = bars.tick(self.insertion());
                    edit.typed = None;
                }
            });
            match value {
                Harmony::Chord(text) => {
                    ui.add(
                        egui::TextEdit::singleline(text)
                            .hint_text("Chord, for example F#m7")
                            .char_limit(32),
                    );
                }
                Harmony::Key { sharps, minor } => {
                    ui.horizontal(|ui| {
                        let label = Harmony::Key {
                            sharps: *sharps,
                            minor: *minor,
                        }
                        .label();
                        egui::ComboBox::from_id_salt("tonic")
                            .selected_text(label)
                            .show_ui(ui, |ui| {
                                for n in -7..=7 {
                                    ui.selectable_value(
                                        sharps,
                                        n,
                                        Harmony::Key {
                                            sharps: n,
                                            minor: *minor,
                                        }
                                        .label(),
                                    );
                                }
                            });
                        ui.checkbox(minor, "Minor");
                    });
                    ui.label("The score shows the key in effect at the start of each bar.");
                }
            }
            ui.separator();
            egui::ScrollArea::vertical()
                .max_height(180.)
                .show(ui, |ui| {
                    for (&at, item) in &entries {
                        if ui
                            .selectable_label(
                                at == edit.tick,
                                format!("{}   {}", show(self.units, at), item.label()),
                            )
                            .clicked()
                        {
                            edit.tick = at;
                            edit.typed = None;
                            *value = item.clone();
                        }
                    }
                });
            ui.label("New entries go on the first MIDI or instrument track.");
            ui.horizontal(|ui| {
                if ui.button("Apply").clicked() {
                    change = Some(Some(value.clone()));
                }
                if ui
                    .add_enabled(
                        entries.contains_key(&edit.tick),
                        egui::Button::new("Remove"),
                    )
                    .clicked()
                {
                    change = Some(None);
                }
                cancel |= ui.button("Cancel").clicked();
            });
            if let Some(told) = edit
                .typed
                .as_ref()
                .and_then(times::Typing::told)
                .or_else(|| Some(edit.error.clone()))
                .filter(|s| !s.is_empty())
            {
                ui.colored_label(C::LIGHT_RED, told);
            }
        });
        if cancel {
            return;
        }
        if let Some(change) = change.filter(|_| edit.typed.is_none()) {
            let before = doc.clone();
            let mut next = before.clone();
            let result = next.set_harmony(edit.tick, chords, change).and_then(|()| {
                if next != before {
                    self.refresh(next, self.path.clone(), self.pool.clone())?;
                    self.history.record(before);
                }
                if chords {
                    self.show.chords = true;
                } else {
                    self.show.keys = true;
                }
                Ok(())
            });
            match result {
                Ok(()) => return,
                Err(e) => edit.error = e.to_string(),
            }
        }
        self.tempo = Some(edit);
    }
    pub(super) fn edit_tempo(&mut self, ctx: &egui::Context) {
        let Some(mut edit) = self.tempo.take() else {
            return;
        };
        if edit.taps.is_some() {
            return self.edit_manual(ctx, edit);
        }
        if edit.harmony.is_some() {
            return self.edit_harmony(ctx, edit);
        }
        let Some(doc) = self.doc.as_ref() else { return };
        let bars = rulers::Bars::new(doc, &self.score);
        let show = |units, tick| event_rows::show_place(units, tick, &bars);
        let mut apply = false;
        let mut remove = false;
        let mut link = None;
        let mut close = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        egui::Modal::new("clock events".into()).show(ctx,|ui|{
            ui.set_width(534.);
            ui.heading("Tempo map");
            ui.label("Tempo changes move tracks by ticks, MIDI events and grid lines. Tracks by samples and cues stay where they are.");
            ui.separator();
            ui.horizontal(|ui|{
                ui.label("Start");
                let read = |units, text: &str| event_rows::read_place(units, text, &bars).ok();
                times::place_field(ui, &mut edit.tick, &mut edit.typed, (self.units, 1.), show, read);
                if ui.button("Cursor").clicked() {
                    (edit.tick, edit.typed) = (bars.tick(self.insertion()), None);
                }
                ui.label("BPM");
                ui.add(egui::DragValue::new(&mut edit.bpm).speed(0.1).range(3.576279..=60_000_000.).fixed_decimals(4));
            });
            ui.monospace(format!("{:.4} BPM effective",60_000_000./f64::from(self.score.tempo_at_tick(edit.tick))));
            ui.separator();
            ui.horizontal(|ui|{
                ui.label("Shape");
                let label=SHAPES.iter().find(|s|s.0==edit.shape).unwrap().1;
                egui::ComboBox::from_id_salt("tempo curve").selected_text(label).show_ui(ui,|ui|{
                    for (shape,name) in SHAPES {ui.selectable_value(&mut edit.shape,shape,name);}
                });
                if edit.shape.is_some(){
                    ui.label("Intervals");
                    ui.add(egui::DragValue::new(&mut edit.intervals).range(1..=4096));
                }
            });
            if edit.shape.is_some(){
                ui.horizontal(|ui|{
                    ui.label("End");
                    let read=|units,text:&str|event_rows::read_place(units,text,&bars).ok();
                    ui.push_id("tempo end",|ui|times::place_field(ui,&mut edit.end,&mut edit.end_typed,(self.units,1.),show,read));
                    ui.label("BPM");
                    ui.add(egui::DragValue::new(&mut edit.last).speed(0.1).range(3.576279..=60_000_000.).fixed_decimals(4));
                });
            }
            let connected=|tick|doc.grouping.tempo_links.binary_search_by_key(&tick,|l|l[0]).is_ok();
            if edit.shape.is_some(){
                ui.checkbox(&mut edit.continuous,"Interpolate BPM continuously between events");
            }
            ui.label("Select a tempo event to edit");
            egui::ScrollArea::vertical().max_height(218.).show(ui, |ui|{
                let song = doc.song.iter().map(|s| ("Session", &s.events));
                let tracks = doc.tracks.iter().filter_map(|t| Some((t.name.as_str(), &*t.midi.as_ref()?.events)));
                for (name, events) in song.chain(tracks) {
                    for event in events.iter().filter(|e|e.meta==Some(0x51)) {
                        let micro=u32::from_be_bytes([0,event.data[0],event.data[1],event.data[2]]);
                        let bpm=60_000_000./f64::from(micro);
                        let curve=if connected(event.tick){"   · Continuous"}else{""};
                        if ui.selectable_label(event.tick==edit.tick,format!("{}   ·   {:.4} BPM   ·   {}{curve}",show(self.units,event.tick),bpm,name)).clicked(){
                            (edit.tick, edit.typed) = (event.tick, None);
                            edit.bpm=bpm;
                        }
                    }
                }
            });
            if edit.shape.is_some(){
                ui.label("Apply replaces all tempo events from Start through End. Continuous ramps need a native session. Turn interpolation off to write stepped MIDI tempos.");
            }else{
                ui.label("Apply replaces every tempo event at this tick. Remove also disconnects its adjoining ramps. Select an existing event to change its link without editing its BPM.");
            }
            ui.horizontal(|ui|{
                apply=ui.button("Apply tempo").clicked();
                remove=edit.shape.is_none() && ui.button("Remove tempo").clicked();
                if edit.shape.is_none(){
                    let on=connected(edit.tick);
                    let name=if on{"Hold to next"}else{"Connect to next"};
                    let has_next=self.score.tempo_events().windows(2).any(|w|w[0].0==edit.tick);
                    if ui.add_enabled(has_next && edit.typed.is_none(),egui::Button::new(name)).clicked(){
                        link=Some(!on);
                    }
                }
                close|=ui.button("Cancel").clicked();
            });
            // What cannot be read has to be put right first.
            apply &= edit.typed.is_none() && (edit.shape.is_none() || edit.end_typed.is_none());
            remove &= edit.typed.is_none();
            let told = match edit.typed.as_ref().or_else(||edit.end_typed.as_ref().filter(|_|edit.shape.is_some())) {
                Some(typed) => typed.told(),
                None => Some(edit.error.clone()),
            };
            if let Some(told) = told.filter(|t| !t.is_empty()) {
                ui.colored_label(C::LIGHT_RED, told);
            }
        });
        if close {
            return;
        }
        if apply || remove || link.is_some() {
            let place = show(self.units, edit.tick);
            let before = doc.clone();
            let mut next = before.clone();
            let micros = apply.then(|| (60_000_000. / edit.bpm).round() as u32);
            let change = match edit.shape {
                Some(shape) if edit.continuous => next.continuous_tempo(
                    edit.tick,
                    edit.end,
                    [edit.bpm, edit.last],
                    shape,
                    edit.intervals,
                ),
                Some(shape) => next.tempo_ramp(
                    edit.tick,
                    edit.end,
                    [edit.bpm, edit.last],
                    shape,
                    edit.intervals,
                ),
                None => match link {
                    Some(on) => next.connect_tempo(edit.tick, on),
                    None => next.set_tempo(edit.tick, micros),
                },
            };
            let outcome = change.and_then(|()| {
                if next != before {
                    self.refresh(next, self.path.clone(), self.pool.clone())?;
                    self.history.record(before);
                    self.status = format!("Tempo map updated · {place}");
                }
                Ok(())
            });
            match outcome {
                Ok(()) => return,
                Err(e) if e.is::<elastic::Later>() => return,
                Err(e) => edit.error = e.to_string(),
            }
        }
        self.tempo = Some(edit);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tap_tempo_forgets_earlier_presses_and_starts_over_after_a_pause() {
        let mut taps = Taps::default();
        assert_eq!(taps.push(0.), None);
        assert_eq!(taps.push(1.), Some(60.));
        assert_eq!(taps.push(1.5), Some(80.));
        for n in 4..9 {
            taps.push(f64::from(n) / 2.);
        }
        assert_eq!(taps.push(4.5), Some(120.));
        assert_eq!(taps.push(30.), None);
        assert_eq!(taps.push(30.75), Some(80.));
    }
}
