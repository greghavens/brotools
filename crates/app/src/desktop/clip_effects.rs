//! Clip Effects settings are applied to whole audio clips in one undo step.
use super::*;
use brotools_engine::{ClipEffects, Clips};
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
    floating: bool,
    live: bool,
    pending: bool,
    // A draft belongs to one selection in one revision only.
    target: Option<(u64, Clips)>,
    generation: u64,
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
        self.effects.pending = false;
        self.effects.draft = preset;
        self.action(Action::Command(Edit::Apply.command()));
        self.effects.target = None;
    }
    pub(super) fn ask_effects(&mut self) {
        if !self.effects.open {
            self.effects.target = None;
            self.effects.live = true;
        }
        self.effects.open = true;
        self.follow_effects();
    }
    fn follow_effects(&mut self) {
        let targets = self
            .doc
            .as_ref()
            .and_then(|doc| self.effects_selection(doc).ok());
        let target = targets.map(|clips| (self.edits, clips));
        let editor = &mut self.effects;
        if editor.target == target {
            return;
        }
        editor.pending = false;
        editor.generation = editor.generation.wrapping_add(1);
        editor.target = target;
        editor.message.clear();
        let Some((_, clips)) = &editor.target else {
            return;
        };
        let Some(doc) = &self.doc else { return };
        let mut all = clips
            .iter()
            .map(|&(t, c)| doc.tracks[t].clips[c].props.effects.as_deref());
        let first = all.next().flatten();
        editor.mixed = all.any(|fx| fx != first);
        editor.draft = first.cloned().unwrap_or_default();
        editor.compare = editor.draft.clone();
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

    pub(super) fn effects_panel(&mut self, ctx: &egui::Context, free: bool) {
        if !self.effects.open {
            return;
        }
        if free {
            self.follow_effects();
        }
        let floating = self.effects.floating;
        let mut close = false;
        let mut toggle = false;
        let mut apply = false;
        let mut panel = |ui: &mut egui::Ui| {
            ui.horizontal_wrapped(|ui| {
                ui.strong("Clip Effects");
                toggle = ui
                    .small_button(if floating { "Dock" } else { "Float" })
                    .clicked();
                close = ui.small_button("Close").clicked();
                if let Some((_, clips)) = &self.effects.target {
                    ui.label(format!("Selected · {}", clips.len()));
                    ui.add_enabled_ui(free, |ui| {
                        let editor = &mut self.effects;
                        ui.add_enabled(
                            !editor.mixed,
                            egui::Checkbox::new(&mut editor.live, "Live"),
                        )
                        .on_hover_text(
                            "Apply each change on release. Disable to prepare several changes.",
                        );
                        apply = ui.button("Apply").clicked();
                    });
                }
            });
            if self.effects.target.is_none() {
                ui.label("Select one or more whole audio clips.");
                return;
            }
            let generation = self.effects.generation;
            ui.push_id(generation, |ui| {
                egui::ScrollArea::both()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.add_enabled_ui(free, |ui| self.effects_controls(ui));
                    });
            });
        };
        if floating {
            egui::Window::new("Clip Effects")
                .id("floating clip effects".into())
                .title_bar(false)
                .default_size([520., 500.])
                .min_size([320., 120.])
                .show(ctx, &mut panel);
        } else {
            let max = (ctx.available_rect().height() * 0.65).max(60.);
            egui::TopBottomPanel::bottom("clip effects dock")
                .resizable(true)
                .default_height(250f32.min(max))
                .height_range(110f32.min(max)..=max)
                .show(ctx, &mut panel);
        }
        if close {
            self.effects.open = false;
            self.effects.pending = false;
            return;
        }
        if toggle {
            self.effects.floating = !floating;
        }
        // Slider focus can outlast the keypress. Wait for actual release,
        // and for numeric text entry to finish, even when the slider keeps focus.
        let released = ctx.input(|i| !i.pointer.any_down() && i.keys_down.is_empty())
            && ctx.output(|o| o.ime.is_none());
        if free
            && (apply
                || self.effects.pending && released && self.effects.live && !self.effects.mixed)
        {
            self.effects.pending = false;
            let before = self.edits;
            self.action(Action::Command(Edit::Apply.command()));
            // Keep Compare on the previous settings until a different edit, undo,
            // or selection changes the target.
            if self.edits != before
                && let Some((revision, _)) = &mut self.effects.target
            {
                *revision = self.edits;
                self.effects.mixed = false;
            }
        }
    }
    fn effects_controls(&mut self, ui: &mut egui::Ui) {
        let editor = &mut self.effects;
        let before = editor.draft.clone();
        if editor.mixed {
            ui.label(
                "Different settings selected. Apply replaces all of them with the settings shown.",
            );
        }
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut editor.draft.bypass, "Bypass");
            if ui
                .button("Compare")
                .on_hover_text("Swap with the previous settings")
                .clicked()
            {
                std::mem::swap(&mut editor.draft, &mut editor.compare);
            }
            if ui.button("Reset").clicked() {
                editor.draft = Default::default();
            }
        });
        let occupied = self.preferences.effects.each_ref().map(Option::is_some);
        if let Some((i, store)) = preferences::preset_buttons(ui, occupied) {
            if store {
                let slot = editor.draft.clone();
                let n = (i + 1).to_string();
                match self
                    .preferences
                    .save("clip_effects", &n, serde_json::json!(&slot))
                {
                    Ok(()) => {
                        self.preferences.effects[i] = Some(slot);
                        editor.message = format!("Stored preset {n}");
                    }
                    Err(e) => editor.message = format!("Cannot store preset · {e}"),
                }
            } else if let Some(slot) = self.preferences.effects[i].clone() {
                editor.compare = std::mem::replace(&mut editor.draft, slot);
            }
        }
        if let Some(saved) = preferences::preset_files(
            ui,
            "Clip Effects",
            || editor.draft.clone(),
            &mut editor.message,
        ) {
            match saved.validate() {
                Ok(()) => editor.compare = std::mem::replace(&mut editor.draft, saved),
                Err(e) => editor.message = format!("Cannot load preset · {e}"),
            }
        }
        if !editor.message.is_empty() {
            ui.label(&editor.message);
        }
        ui.separator();
        for (i, p) in ClipEffects::parameters()
            .iter()
            .enumerate()
            .filter(|(_, p)| !p.hidden)
        {
            match i {
                0 => {
                    ui.strong("Input and output");
                }
                7 => {
                    ui.strong("Expander");
                }
                14 => {
                    ui.strong("Compressor");
                }
                21 => {
                    ui.strong("Detector");
                }
                24 => {
                    ui.strong("Filters and EQ");
                }
                56 => {
                    ui.strong("Fader and gate");
                }
                _ => {}
            }
            if p.id == "all_linked" {
                continue;
            }
            if p.id == "key_source" {
                ui.strong("Sidechain");
                // Clips have no external key route.
                continue;
            }
            let old = editor.draft.value(p);
            let mut value = old;
            if p.choices.is_empty() {
                let slider = egui::Slider::new(&mut value, p.min..=p.max)
                    .logarithmic(p.log)
                    .suffix(p.unit)
                    .text(p.name);
                ui.add(slider);
            } else {
                ui.horizontal_wrapped(|ui| {
                    ui.label(p.name);
                    for (n, label) in p.choices.iter().enumerate() {
                        ui.selectable_value(&mut value, n as f32, *label);
                    }
                });
            }
            if value != old {
                editor.draft.controls.insert(p.id.into(), p.tidy(value));
            }
        }

        if before != editor.draft {
            editor.pending = editor.live && !editor.mixed;
        }
    }
}

#[test]
fn clip_effects_commands_and_storage() -> Result<()> {
    let mut w = tools::tests::Window::new()?;
    w.studio.pick_clip(0, 0);
    w.studio.ask_effects();
    assert!(w.studio.effects.open);
    let frame = |w: &mut tools::tests::Window| {
        let _ = w
            .ctx
            .run(Default::default(), |ctx| w.studio.effects_panel(ctx, true));
    };
    assert!(!w.studio.dialog_open());
    frame(&mut w);
    w.studio.effects.draft.bypass = true;
    w.studio.effects.pending = true;
    w.studio.pick_clip(1, 0);
    frame(&mut w);
    assert!(!w.studio.effects.draft.bypass);
    assert!(
        w.studio.doc.as_ref().unwrap().tracks[1].clips[0]
            .props
            .effects
            .is_none()
    );
    w.studio.effects.floating = true;
    w.studio.effects.draft.controls.insert("trim".into(), 3.);
    w.studio.effects.pending = true;
    let arrow = |w: &mut tools::tests::Window, pressed: bool| {
        let event = egui::Event::Key {
            key: egui::Key::ArrowRight,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Default::default(),
        };
        let input = egui::RawInput {
            events: vec![event],
            ..Default::default()
        };
        let _ = w.ctx.run(input, |ctx| w.studio.effects_panel(ctx, true));
    };
    arrow(&mut w, true);
    frame(&mut w);
    assert!(w.studio.effects.pending);
    assert!(
        w.studio.doc.as_ref().unwrap().tracks[1].clips[0]
            .props
            .effects
            .is_none()
    );
    arrow(&mut w, false);
    assert_eq!(
        w.studio.doc.as_ref().unwrap().tracks[1].clips[0]
            .props
            .effects
            .as_ref()
            .unwrap()
            .controls["trim"],
        3.
    );
    w.studio.run(Action::Undo(false))?;
    frame(&mut w);
    assert!(!w.studio.effects.draft.controls.contains_key("trim"));
    w.studio.pick_clip(0, 0);
    frame(&mut w);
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

    // Two identical recordings play together. Reducing just one from unity
    // to a quarter leaves about five eighths of the combined level.
    let mut room = hear::tests::Room::new()?;
    room.play()?;
    let level = |block: Vec<f32>| block.iter().map(|x| x.abs()).sum::<f32>();
    let before = level(room.step(20));
    let at = room.studio.cursor;
    room.studio.pick_clip(0, 0);
    room.studio.ask_effects();
    room.studio
        .effects
        .draft
        .controls
        .insert("trim".into(), -12.);
    room.studio.effects.pending = true;
    let _ = w.ctx.run(Default::default(), |ctx| {
        room.studio.effects_panel(ctx, true)
    });
    let after = level(room.step(20));
    assert!(room.studio.playback.is_some() && room.studio.cursor > at);
    assert!(
        (0.4..0.85).contains(&(after / before)),
        "{after} vs {before}"
    );
    Ok(())
}
