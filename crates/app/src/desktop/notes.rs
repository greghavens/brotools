use super::*;
use brotools_engine::{
    Track,
    midi::{MidiTrack, NoteEdit},
};

pub(super) struct Roll {
    pub track: usize,
    on: Option<usize>,
    edit: NoteEdit,
    baseline: Option<NoteEdit>,
    channel: u8,
    scroll_to_key: bool,
    zoom: f32,
    error: String,
}

impl Roll {
    pub(super) fn changed(&self) -> bool {
        let mut current = self.edit;
        current.channel = self.channel - 1;
        self.baseline != Some(current)
    }
    pub fn new(track: usize, ppq: u16) -> Self {
        let edit = NoteEdit {
            channel: 0,
            key: 60,
            velocity: 100,
            tick: 0,
            length: u64::from(ppq),
        };
        Self {
            track,
            on: None,
            edit,
            baseline: Some(edit),
            channel: 1,
            scroll_to_key: true,
            zoom: 1.,
            error: String::new(),
        }
    }
    fn select(&mut self, n: &brotools_engine::midi::Note, m: &MidiTrack) {
        let Some(off) = n.off else {
            self.error = "Missing note-off. This event is preserved read-only.".into();
            return;
        };
        let tick = m.events[n.on].tick;
        self.edit = NoteEdit {
            channel: n.channel,
            key: n.key,
            velocity: n.velocity,
            tick,
            length: m.events[off].tick - tick,
        };
        self.channel = n.channel + 1;
        self.baseline = Some(self.edit);
        self.on = Some(n.on);
        self.error.clear();
    }
}

impl Studio {
    pub(super) fn add_midi(&mut self, path: Option<PathBuf>) -> Result<()> {
        let mut next = self.doc.clone().unwrap_or(Session {
            grouping: Default::default(),
            timecode: Default::default(),
            pan_depth: Default::default(),
            bit_depth: brotools_engine::Depth::Int24,
            split_stereo: false,
            container: Default::default(),
            version: 1,
            locations: vec![],
            minimum_frames: None,
            sample_rate: 48000,
            tracks: vec![],
        });
        let current = next
            .tracks
            .iter()
            .find_map(|t| t.midi.as_ref().map(|m| m.ppq));
        let first = next.tracks.len();
        if let Some(input) = path {
            if current.is_some() {
                return Err(
                    "Project already has a MIDI clock. Open the other file separately.".into(),
                );
            }
            let incoming = brotools_session_import::read_midi(&input, next.sample_rate)?;
            next.tracks.extend(incoming.tracks);
        } else {
            for t in &mut next.tracks {
                if let Some(m) = &mut t.midi {
                    m.format = 1;
                }
            }
            let name = format!("Instrument {}", first + 1);
            next.tracks.push(Track {
                props: Default::default(),
                frozen: None,
                take: None,
                routing: Default::default(),
                gain_points: Default::default(),
                input: None,
                origin: None,
                pan_points: Default::default(),
                inserts: vec![],
                midi: Some(MidiTrack::empty(current.unwrap_or(480), &name)),
                name,
                gain: 1.,
                balance: 0.,
                pan: None,
                mute: false,
                clips: vec![],
            });
        }
        let project = if self.path.as_os_str().is_empty() {
            std::env::current_dir()?.join("Untitled.brotools")
        } else {
            self.path.clone()
        };
        let old = self.doc.clone();
        self.refresh(next, project, self.pool.clone())?;
        if let Some(old) = old {
            self.history.record(old)
        }
        self.status = format!(
            "Native sine · Notes and CC64 only · {} unmatched events · {} zero-frame notes",
            self.score.unmatched, self.score.silent
        );
        Ok(())
    }
    pub(super) fn midi_menu(&mut self, ui: &mut egui::Ui) {
        ui.menu_button("MIDI", |ui| {
            if ui.button("New instrument track").clicked() {
                ui.close();
                if let Err(e) = self.add_midi(None) {
                    self.status = e.to_string()
                }
            }
            if ui.button("Import MIDI file…").clicked() {
                ui.close();
                if let Some(path) = FileDialog::new()
                    .add_filter("Standard MIDI file", &["mid", "midi"])
                    .pick_file()
                    && let Err(e) = self.add_midi(Some(path))
                {
                    self.status = e.to_string()
                }
            }
            if let Some(doc) = &self.doc
                && doc.tracks.iter().any(|t| t.midi.is_some())
            {
                if ui.button("Export MIDI events…").clicked() {
                    ui.close();
                    if let Some(mut p) = FileDialog::new()
                        .set_file_name("Sequence.mid")
                        .add_filter("MIDI", &["mid", "midi"])
                        .save_file()
                    {
                        if p.extension().is_none() {
                            p.set_extension("mid");
                        }
                        self.status = match brotools_session_import::export_midi(doc, &p) {
                            Ok(()) => format!("MIDI events only · {}", p.display()),
                            Err(e) => e.to_string(),
                        }
                    }
                }
                ui.separator();
                ui.menu_button("Instrument sound…", |ui| {
                    for (i, t) in doc.tracks.iter().enumerate() {
                        let Some(seq) = &t.midi else { continue };
                        if ui
                            .button(format!(
                                "{}   ·   {}   ·   {:?}",
                                i + 1,
                                t.name,
                                seq.patch.wave
                            ))
                            .clicked()
                        {
                            self.synth = Some(SynthEditor {
                                track: i,
                                patch: seq.patch,
                                error: String::new(),
                            });
                            ui.close();
                        }
                    }
                });
                if ui.button("Edit tempo map…").clicked() {
                    self.open_tempo();
                    ui.close();
                }
                ui.label("Native instrument · Notes and sustain");
                ui.label("Other messages preserved for export");
            }
        });
    }

    pub(super) fn piano_roll(&mut self, ctx: &egui::Context) {
        let Some(mut roll) = self.roll.take() else {
            return;
        };
        let Some(doc) = &self.doc else { return };
        let Some(track) = doc.tracks.get(roll.track) else {
            return;
        };
        let Some(seq) = &track.midi else { return };
        let notes = &self.score.notes[roll.track];
        let mut close = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let mut apply = false;
        let mut delete = false;
        egui::Modal::new("piano-roll".into()).show(ctx, |ui| {
            let size = ctx.content_rect().size();
            let width = (size.x - 100.).clamp(400., 1140.);
            ui.set_width(width);
            ui.horizontal(|ui| {
                ui.heading("Piano roll");
                ui.label(RichText::new(&track.name).color(ACCENT));
                ui.separator();
                ui.label(format!("{} ticks / quarter", seq.ppq));
                ui.add(egui::Slider::new(&mut roll.zoom, 1.0..=16.0).text("Zoom"));
            });
            ui.label("Select a note or click to insert. Grid snaps to sixteenths.");
            roll.grid(ui, seq, notes, width, size.y);
            ui.horizontal_wrapped(|ui| {
                ui.label("Channel");
                ui.add(egui::DragValue::new(&mut roll.channel).range(1..=16));
                ui.label("Key");
                ui.add(egui::DragValue::new(&mut roll.edit.key).range(0..=127));
                ui.label("Velocity");
                ui.add(egui::DragValue::new(&mut roll.edit.velocity).range(1..=127));
                ui.label("Start");
                ui.add(egui::DragValue::new(&mut roll.edit.tick));
                ui.label("Length");
                ui.add(egui::DragValue::new(&mut roll.edit.length));
            });
            ui.horizontal(|ui| {
                apply = ui
                    .button(if roll.on.is_some() {
                        "Apply note"
                    } else {
                        "Insert note"
                    })
                    .clicked();
                delete = ui
                    .add_enabled(roll.on.is_some(), egui::Button::new("Delete note"))
                    .clicked();
                close |= ui.button("Done").clicked();
                if !roll.error.is_empty() {
                    ui.colored_label(C::LIGHT_RED, &roll.error);
                }
            });
        });
        if apply || delete {
            roll.edit.channel = roll.channel - 1;
            let mut next = doc.clone();
            let before = doc.clone();
            match next
                .edit_note(roll.track, roll.on, (!delete).then_some(roll.edit))
                .and_then(|_| self.refresh(next, self.path.clone(), self.pool.clone()))
            {
                Ok(()) => {
                    self.history.record(before);
                    roll.on = None;
                    roll.edit.tick = roll.edit.tick.saturating_add(roll.edit.length);
                    roll.baseline = Some(roll.edit);
                    roll.error.clear();
                    self.status = "MIDI edited · Native instrument".into();
                }
                Err(e) => roll.error = e.to_string(),
            }
        }
        if !close {
            self.roll = Some(roll)
        }
    }
}

impl Roll {
    fn grid(
        &mut self,
        ui: &mut egui::Ui,
        seq: &MidiTrack,
        notes: &[brotools_engine::midi::Note],
        width: f32,
        height: f32,
    ) {
        let beat = u64::from(seq.ppq);
        let last = seq.events.last().map_or(0, |e| e.tick);
        let span = last.saturating_add(beat * 4).max(beat * 16);
        let px = (width - 90.) * self.zoom / span as f32;
        let row = 16.;
        let height = (height - 280.).clamp(130., 480.);
        let mut scroll = egui::ScrollArea::both()
            .scroll_source(egui::scroll_area::ScrollSource {
                drag: false,
                ..Default::default()
            })
            .id_salt(("keys", self.track))
            .max_height(height)
            .auto_shrink([false, false]);
        if self.scroll_to_key {
            let key = notes.first().map_or(60, |n| n.key);
            scroll =
                scroll.vertical_scroll_offset(((127 - key) as f32 * row - height / 2.).max(0.));
            self.scroll_to_key = false;
        }
        scroll.show(ui, |ui| {
            let (r, res) = ui.allocate_exact_size(
                vec2(span as f32 * px + 60., 128. * row),
                egui::Sense::click(),
            );
            let p = ui.painter_at(r);
            let left = r.left() + 56.;
            let x = |tick: u64| left + tick as f32 * px;
            let y = |key: u8| r.top() + f32::from(127 - key) * row;
            for key in 0..128u8 {
                let black = matches!(key % 12, 1 | 3 | 6 | 8 | 10);
                let rect = Rect::from_min_size(pos2(r.left(), y(key)), vec2(r.width(), row - 1.));
                if !ui.is_rect_visible(rect) {
                    continue;
                }
                p.rect_filled(rect, 0., if black { BG } else { PANEL });
                let key_box = Rect::from_min_size(rect.min, vec2(53., row - 1.));
                p.rect_filled(
                    key_box,
                    1.,
                    if black {
                        C::from_gray(49)
                    } else {
                        C::from_gray(185)
                    },
                );
                let name = [
                    "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
                ][usize::from(key % 12)];
                p.text(
                    key_box.center(),
                    Align2::CENTER_CENTER,
                    format!("{name}{}", (key / 12) as i16 - 1),
                    FontId::monospace(11.),
                    if black { C::WHITE } else { BG },
                );
            }
            let spacing = beat as f32 * px;
            let skip = (6. / spacing).ceil().max(1.) as u64;
            for i in (0..=span / beat).step_by(skip as usize) {
                p.vline(
                    x(i * beat),
                    r.y_range(),
                    Stroke::new(1_f32, C::from_gray(if i % 4 == 0 { 95 } else { 58 })),
                );
            }
            let click = res
                .clicked()
                .then(|| res.interact_pointer_pos())
                .flatten()
                .filter(|pt| pt.x >= left);
            let mut hit = None;
            for n in notes {
                let t = seq.events[n.on].tick;
                let end = n.off.map_or(last, |off| seq.events[off].tick);
                let note = Rect::from_min_size(
                    pos2(x(t), y(n.key)),
                    vec2((x(end) - x(t)).max(3.), row - 1.),
                );
                if !ui.is_rect_visible(note) {
                    continue;
                }
                let c = if Some(n.on) == self.on {
                    C::WHITE
                } else {
                    PALETTE[n.channel as usize % PALETTE.len()]
                        .gamma_multiply(0.45 + 0.55 * f32::from(n.velocity) / 127.)
                };
                p.rect_filled(note, 2., c);
                if click.is_some_and(|pt| note.contains(pt)) {
                    hit = Some(n);
                }
            }
            if let Some(n) = hit {
                self.select(n, seq)
            } else if let Some(pt) = click {
                self.on = None;
                self.baseline = None;
                self.edit.key = 127 - ((pt.y - r.top()) / row).clamp(0., 127.) as u8;
                let steps = (f64::from(pt.x - left) * 4. / f64::from(px) / beat as f64).floor();
                self.edit.tick = (steps * beat as f64 / 4.).round() as u64;
                self.edit.length = self.edit.length.max(1);
                self.error.clear();
            }
            if self.on.is_none() {
                p.rect_stroke(
                    Rect::from_min_size(
                        pos2(x(self.edit.tick), y(self.edit.key)),
                        vec2((px * self.edit.length as f32).max(3.), row - 1.),
                    ),
                    2.,
                    Stroke::new(1.5_f32, ACCENT),
                    egui::StrokeKind::Inside,
                );
            }
        });
    }
}

pub(super) struct SynthEditor {
    track: usize,
    patch: brotools_engine::midi::Patch,
    error: String,
}

impl Studio {
    pub(super) fn synth_editor(&mut self, ctx: &egui::Context) {
        use brotools_engine::midi::{Patch, Wave};
        let Some(mut editor) = self.synth.take() else {
            return;
        };
        let Some(doc) = &self.doc else { return };
        let Some(track) = doc.tracks.get(editor.track) else {
            return;
        };
        let Some(midi) = &track.midi else { return };
        let mut close = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let mut apply = false;
        egui::Modal::new("native instrument".into()).show(ctx,|ui|{
            ui.set_width(410.);
            ui.heading("Native instrument");
            ui.label(RichText::new(&track.name).color(ACCENT));
            ui.separator();
            let patch=&mut editor.patch;
            ui.horizontal(|ui| {
                for (wave,label) in [(Wave::Sine,"Sine"),(Wave::Triangle,"Triangle"),(Wave::Saw,"Saw"),(Wave::Square,"Square")] {
                    ui.selectable_value(&mut patch.wave,wave,label);
                }
            });
            ui.add(egui::Slider::new(&mut patch.tuning_cents,-2400..=2400).text("Tune · cents"));
            ui.add(egui::Slider::new(&mut patch.attack_ms,0..=u16::MAX).logarithmic(true).text("Attack · ms"));
            ui.add(egui::Slider::new(&mut patch.decay_ms,0..=u16::MAX).logarithmic(true).text("Decay · ms"));
            ui.add(egui::Slider::new(&mut patch.sustain_percent,0..=100).text("Sustain · %"));
            ui.add(egui::Slider::new(&mut patch.release_ms,0..=u16::MAX).logarithmic(true).text("Release · ms"));
            ui.label("Attack and release fit inside the played note. MIDI export carries the events. Save the project to keep the sound.");
            ui.separator();
            ui.horizontal(|ui|{
                apply=ui.add_enabled(*patch!=midi.patch,egui::Button::new("Apply sound")).clicked();
                if ui.button("Reset").clicked(){*patch=Patch::default();}
                close|=ui.button("Cancel").clicked();
            });
            if !editor.error.is_empty(){ui.colored_label(C::LIGHT_RED,&editor.error);}
        });
        if close {
            return;
        }
        if apply {
            let before = doc.clone();
            let mut next = before.clone();
            if let Some(seq) = &mut next.tracks[editor.track].midi {
                seq.patch = editor.patch;
            }
            match self.refresh(next, self.path.clone(), self.pool.clone()) {
                Ok(()) => {
                    self.history.record(before);
                    self.status = "Instrument updated".into();
                    return;
                }
                Err(e) => editor.error = e.to_string(),
            }
        }
        self.synth = Some(editor);
    }

    pub(super) fn patch_dirty(&self) -> bool {
        self.synth.as_ref().is_some_and(|edit| {
            self.doc
                .as_ref()
                .and_then(|d| d.tracks.get(edit.track))
                .and_then(|t| t.midi.as_ref())
                .is_none_or(|m| m.patch != edit.patch)
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn uncommitted_note_tracks_channel_and_position() {
        let mut roll = Roll::new(0, 480);
        assert!(!roll.changed());
        roll.channel = 2;
        assert!(roll.changed());
        roll.channel = 1;
        assert!(!roll.changed());
        roll.edit.tick = 42;
        assert!(roll.changed());
        roll.baseline = Some(roll.edit);
        assert!(!roll.changed());
        roll.baseline = None;
        assert!(roll.changed());
    }
    #[test]
    fn midi_begins_a_24_bit_session_and_leaves_others_alone() -> Result<()> {
        use brotools_engine::Depth;
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("one.mid");
        let mut bytes = b"MThd\0\0\0\x06\0\0\0\x01\x01\xe0MTrk\0\0\0\x0c".to_vec();
        bytes.extend(b"\0\x90\x3c\x40\x60\x80\x3c\0\0\xff\x2f\0");
        std::fs::write(&path, bytes)?;
        let depth = |studio: &Studio| studio.doc.as_ref().unwrap().bit_depth;
        for input in [Some(path.clone()), None] {
            let mut studio = Studio::default();
            studio.add_midi(input)?;
            assert_eq!(depth(&studio), Depth::Int24);
        }
        let mut studio = Studio {
            doc: Some(blank()),
            ..Default::default()
        };
        studio.add_midi(Some(path))?;
        assert_eq!(depth(&studio), Depth::Float);
        Ok(())
    }
}
