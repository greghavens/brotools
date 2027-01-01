//! Clip Effects settings are applied to whole audio clips in one undo step.
use super::*;
use brotools_engine::ClipEffects;
use gain_commands::Gain;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Edit {
    Apply,
    Paste,
    Bypass,
    Clear,
    Render,
}
impl Edit {
    pub fn command(self) -> edits::Command {
        edits::Command::Gain(Gain::Effects(self))
    }
}

#[derive(Default)]
pub(super) struct Editor {
    pub open: bool,
    draft: ClipEffects,
    compare: ClipEffects,
    mixed: bool,
    pub copied: Option<ClipEffects>,
    message: String,
}

impl Studio {
    fn selected_effects(&self) -> Result<(Option<ClipEffects>, bool)> {
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let clips = self.effects_selection(doc)?;
        let mut all = clips
            .iter()
            .map(|&(t, c)| doc.tracks[t].clips[c].props.effects.as_deref());
        let first = all.next().ok_or("select a whole audio clip")?;
        Ok((first.cloned(), all.any(|fx| fx != first)))
    }
    pub(super) fn apply_effects_slot(&mut self, n: usize) {
        let Some(preset) = self.preferences.effects[n].clone() else {
            self.status = format!("Clip Effects preset {} is empty", n + 1);
            return;
        };
        self.effects.draft = preset;
        self.action(Action::Command(Edit::Apply.command()));
    }
    pub(super) fn ask_effects(&mut self) {
        match self.selected_effects() {
            Ok((settings, mixed)) => {
                let editor = &mut self.effects;
                editor.draft = settings.unwrap_or_default();
                editor.compare = editor.draft.clone();
                editor.message.clear();
                editor.mixed = mixed;
                editor.open = true;
            }
            Err(e) => self.status = format!("Error · {e}"),
        }
    }
    pub(super) fn copy_effects(&mut self, cut: bool) {
        let mut copy = || -> Result<ClipEffects> {
            let (settings, mixed) = self.selected_effects()?;
            if mixed {
                return Err("select clips with the same Clip Effects settings".into());
            }
            let settings = settings.ok_or("the selected clip has no Clip Effects")?;
            if cut {
                self.command(Edit::Clear.command())?;
            }
            Ok(settings)
        };
        match copy() {
            Ok(settings) => {
                self.effects.copied = Some(settings);
                self.status = if cut {
                    "Cut Clip Effects"
                } else {
                    "Copied Clip Effects"
                }
                .into();
            }
            Err(e) => self.status = format!("Error · {e}"),
        }
    }
    pub(super) fn change_effects(
        &self,
        doc: &mut Session,
        pool: &mut MediaPool,
        edit: Edit,
    ) -> Result<(String, Vec<PathBuf>)> {
        let clips = self.effects_selection(doc)?;
        let mut files = Vec::new();
        let said = match edit {
            Edit::Apply => {
                doc.set_clip_effects(&clips, Some(&self.effects.draft))?;
                "Applied Clip Effects"
            }
            Edit::Paste => {
                let fx = self
                    .effects
                    .copied
                    .as_ref()
                    .ok_or("copy Clip Effects first")?;
                doc.set_clip_effects(&clips, Some(fx))?;
                "Pasted Clip Effects"
            }
            Edit::Bypass => {
                doc.bypass_clip_effects(&clips)?;
                "Changed Clip Effects bypass"
            }
            Edit::Clear => {
                doc.set_clip_effects(&clips, None)?;
                "Cleared Clip Effects"
            }
            Edit::Render => {
                let now = self.doc.as_ref().ok_or("open a session")?;
                let reserved = self.history.reserved(&self.path, now);
                files = doc.render_clip_effects(&self.path, pool, &clips, &reserved)?;
                "Rendered Clip Effects"
            }
        };
        Ok((said.into(), files))
    }

    pub(super) fn effects_dialog(&mut self, ctx: &egui::Context) {
        let editor = &mut self.effects;
        let mut cancel = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let mut apply = false;
        egui::Modal::new("clip-effects".into()).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 96.).clamp(320., 510.));
            ui.heading("Clip Effects");
            if editor.mixed {
                ui.label("Different settings selected. Apply replaces all of them with the settings shown.");
            }
            ui.horizontal_wrapped(|ui| {
                ui.checkbox(&mut editor.draft.bypass,"Bypass");
                if ui.button("Compare").on_hover_text("Swap with the previous settings").clicked() {
                    std::mem::swap(&mut editor.draft,&mut editor.compare);
                }
                if ui.button("Reset").clicked() {
                    editor.draft = Default::default();
                }
            });
            let occupied = self.preferences.effects.each_ref().map(Option::is_some);
            if let Some((i,store)) = preferences::preset_buttons(ui, occupied) {
                if store {
                    let slot = editor.draft.clone();
                    let n = (i+1).to_string();
                    match self.preferences.save("clip_effects", &n, serde_json::json!(&slot)) {
                        Ok(()) => {
                            self.preferences.effects[i] = Some(slot);
                            editor.message = format!("Stored preset {n}");
                        }
                        Err(e) => editor.message = format!("Cannot store preset · {e}"),
                    }
                } else if let Some(slot) = self.preferences.effects[i].clone() {
                    editor.compare = std::mem::replace(&mut editor.draft,slot);
                }
            }
            if let Some(saved) = preferences::preset_files(ui, "Clip Effects", || editor.draft.clone(), &mut editor.message) {
                match saved.validate() {
                    Ok(()) => editor.compare = std::mem::replace(&mut editor.draft, saved),
                    Err(e) => editor.message = format!("Cannot load preset · {e}"),
                }
            }
            if !editor.message.is_empty() { ui.label(&editor.message); }
            ui.separator();
            let height = (ctx.content_rect().height()-320.).clamp(100., 490.);
            egui::ScrollArea::vertical().max_height(height).show(ui,|ui| {
                for (i,p) in ClipEffects::parameters().iter().enumerate().filter(|(_,p)| !p.hidden) {
                    match i {
                        0 => {ui.strong("Input and output");}
                        7 => {ui.strong("Expander");}
                        14 => {ui.strong("Compressor");}
                        21 => {ui.strong("Detector");}
                        24 => {ui.strong("Filters and EQ");}
                        _ => {}
                    }
                    let old = editor.draft.value(p);
                    let mut value = old;
                    if p.choices.is_empty() {
                        let slider = egui::Slider::new(&mut value,p.min..=p.max).logarithmic(p.log).suffix(p.unit).text(p.name);
                        ui.add(slider);
                    } else {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(p.name);
                            for (n,label) in p.choices.iter().enumerate() {
                                ui.selectable_value(&mut value,n as f32,*label);
                            }
                        });
                    }
                    if value != old { editor.draft.controls.insert(p.id.into(),p.tidy(value)); }
                }
            });
            ui.separator();
            ui.horizontal(|ui| {
                apply = ui.button("Apply").clicked();
                cancel |= ui.button("Cancel").clicked();
            });
        });
        if cancel {
            editor.open = false;
        } else if apply {
            editor.open = false;
            self.action(Action::Command(Edit::Apply.command()));
        }
    }
}

#[test]
fn clip_effects_commands_and_storage() -> Result<()> {
    let mut w = tools::tests::Window::new()?;
    w.studio.pick_clip(0, 0);
    w.studio.ask_effects();
    assert!(w.studio.effects.open);
    w.frame(vec![]);
    let s = &mut w.studio;
    s.effects.open = false;
    s.effects.draft.controls.insert("trim".into(), 4.);
    let fx = s.effects.draft.clone();
    let settings = |s: &Studio| {
        s.doc.as_ref().unwrap().tracks[0].clips[0]
            .props
            .effects
            .clone()
    };
    let apply = |s: &mut Studio, how: Edit| {
        s.pick_clip(0, 0);
        s.run(Action::Command(how.command()))
    };
    apply(s, Edit::Apply)?;
    assert_eq!(settings(s).as_deref(), Some(&fx));
    s.run(Action::Undo(false))?;
    assert!(settings(s).is_none());
    s.run(Action::Undo(true))?;
    s.pick_clip(0, 0);
    s.copy_effects(true);
    assert!(settings(s).is_none());
    apply(s, Edit::Paste)?;
    assert_eq!(settings(s).as_deref(), Some(&fx));
    apply(s, Edit::Bypass)?;
    assert!(settings(s).unwrap().bypass);
    apply(s, Edit::Bypass)?;
    apply(s, Edit::Render)?;
    assert!(settings(s).is_none());
    s.run(Action::Undo(false))?;
    assert_eq!(settings(s).as_deref(), Some(&fx));
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("Preset.json");
    preferences::save_preset(&path, &fx)?;
    assert!(preferences::save_preset(&path, &fx).is_err());
    assert_eq!(preferences::load_preset::<ClipEffects>(&path)?, fx);
    let prefs = &mut s.preferences;
    prefs.file = Some(dir.path().join("Preferences.json"));
    prefs.save("clip_effects", "1", serde_json::json!(fx))?;
    prefs.save(
        "clip_effects",
        "2",
        serde_json::json!({"bypass":false,"controls":{"trim":50.}}),
    )?;
    prefs.load(&mut Default::default(), &mut false, &mut Default::default());
    assert_eq!(prefs.effects[0], Some(fx));
    assert!(prefs.effects[1].is_none());
    Ok(())
}
