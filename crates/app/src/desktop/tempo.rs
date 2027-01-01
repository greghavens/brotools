//! Tempo changes are shared by all metrical tracks.
use super::*;

pub(super) struct Editor {
    tick: u64,
    bpm: f64,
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
    pub(super) fn open_tempo(&mut self) {
        let tick = match self.score.tick_at_frame(self.cursor) {
            Ok(tick) => tick,
            Err(e) => {
                self.status = format!("Error · {e}");
                return;
            }
        };
        self.tempo = Some(Editor {
            tick,
            bpm: 60_000_000. / f64::from(self.score.tempo_at_tick(tick)),
            error: String::new(),
            typed: None,
        });
    }

    pub(super) fn edit_tempo(&mut self, ctx: &egui::Context) {
        let Some(mut edit) = self.tempo.take() else {
            return;
        };
        let Some(doc) = self.doc.as_ref() else { return };
        let bars = rulers::Bars::new(doc, &self.score);
        let show = |units, tick| event_rows::show_place(units, tick, &bars);
        let mut apply = false;
        let mut remove = false;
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
                if ui.button("Cursor").clicked()
                    && let Ok(tick) = self.score.tick_at_frame(self.cursor) {(edit.tick, edit.typed) = (tick, None);}
                ui.label("BPM");
                ui.add(egui::DragValue::new(&mut edit.bpm).speed(0.1).range(3.576279..=60_000_000.).fixed_decimals(4));
            });
            ui.monospace(format!("{:.4} BPM effective",60_000_000./f64::from(self.score.tempo_at_tick(edit.tick))));
            ui.separator();
            ui.label("Select a tempo event to edit");
            egui::ScrollArea::vertical().max_height(218.).show(ui, |ui|{
                let song = doc.song.iter().map(|s| ("Session", &s.events));
                let tracks = doc.tracks.iter().filter_map(|t| Some((t.name.as_str(), &*t.midi.as_ref()?.events)));
                for (name, events) in song.chain(tracks) {
                    for event in events.iter().filter(|e|e.meta==Some(0x51)) {
                        let micro=u32::from_be_bytes([0,event.data[0],event.data[1],event.data[2]]);
                        let bpm=60_000_000./f64::from(micro);
                        if ui.selectable_label(event.tick==edit.tick,format!("{}   ·   {:.4} BPM   ·   {}",show(self.units,event.tick),bpm,name)).clicked(){
                            (edit.tick, edit.typed) = (event.tick, None);
                            edit.bpm=bpm;
                        }
                    }
                }
            });
            ui.label("Apply replaces every tempo event at this place. Remove restores the prior tempo. Initial default is 120 BPM.");
            ui.horizontal(|ui|{
                apply=ui.button("Apply tempo").clicked();
                remove=ui.button("Remove tempo").clicked();
                close|=ui.button("Cancel").clicked();
            });
            // What cannot be read has to be put right first.
            apply &= edit.typed.is_none();
            remove &= edit.typed.is_none();
            let told = match &edit.typed {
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
        if apply || remove {
            let place = show(self.units, edit.tick);
            let before = doc.clone();
            let mut next = before.clone();
            let micros = apply.then(|| (60_000_000. / edit.bpm).round() as u32);
            let outcome = next.set_tempo(edit.tick, micros).and_then(|()| {
                if next != before {
                    self.refresh(next, self.path.clone(), self.pool.clone())?;
                    self.history.record(before);
                    self.status = format!("Tempo map updated · {place}");
                }
                Ok(())
            });
            match outcome {
                Ok(()) => return,
                Err(e) => edit.error = e.to_string(),
            }
        }
        self.tempo = Some(edit);
    }
}
