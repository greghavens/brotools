use super::*;
use brotools_engine::{Track, midi::MidiTrack};

impl Studio {
    pub(super) fn add_midi(&mut self, path: Option<PathBuf>) -> Result<()> {
        let mut next = self.doc.clone().unwrap_or(Session {
            grouping: Default::default(),
            timecode: Default::default(),
            pan_depth: Default::default(),
            bit_depth: brotools_engine::Depth::Int24,
            song: None,
            split_stereo: false,
            bar_offset: 0,
            container: Default::default(),
            outputs: vec![],
            loose: vec![],
            video: None,
            version: 1,
            locations: vec![],
            minimum_frames: None,
            sample_rate: 48000,
            tracks: vec![],
        });
        let current = next.ppq();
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
                mute_points: Default::default(),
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
                if ui
                    .add_enabled(self.conductor(), egui::Button::new("Edit tempo map…"))
                    .clicked()
                {
                    self.open_tempo();
                    ui.close();
                }
                ui.label("Native instrument · Notes and sustain");
                ui.label("Other messages preserved for export");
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
