//! Docked and floating panels share the same session and selection.
use super::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
enum Tab {
    #[default]
    Clips,
    Notes,
    Custom,
}
impl Tab {
    fn label(self) -> &'static str {
        match self {
            Self::Clips => "Clip List",
            Self::Notes => "Project Notes",
            Self::Custom => "Custom Panel",
        }
    }
}

enum Block {
    Text(String),
    Session,
    Notes,
    Locations(String),
}
struct Extension {
    title: String,
    blocks: Vec<Block>,
}
impl Extension {
    fn load(path: &std::path::Path) -> Result<Self> {
        use std::io::Read;
        if !path.is_file() {
            return Err("Choose a panel file".into());
        }
        let mut bytes = Vec::new();
        std::fs::File::open(path)?
            .take(65537)
            .read_to_end(&mut bytes)?;
        if bytes.len() > 65536 {
            return Err("Panel exceeds 64 KiB".into());
        }
        Self::parse(&bytes)
    }
    fn parse(bytes: &[u8]) -> Result<Self> {
        let data: serde_json::Value = serde_json::from_slice(bytes)?;
        let invalid = "Use a version 1 panel with a title and 1–32 blocks";
        if data.as_object().is_none_or(|o| o.len() != 3) || data["version"] != 1 {
            return Err(invalid.into());
        }
        let title = data["title"]
            .as_str()
            .filter(|s| !s.trim().is_empty() && s.len() <= 32 && !s.chars().any(char::is_control))
            .ok_or(invalid)?;
        let rows = data["blocks"]
            .as_array()
            .filter(|a| (1..=32).contains(&a.len()))
            .ok_or(invalid)?;
        let mut blocks = Vec::new();
        for row in rows {
            blocks.push(match row.as_str() {
                Some("session") => Block::Session,
                Some("notes") => Block::Notes,
                _ => {
                    let obj = row.as_object().filter(|o| o.len() == 1).ok_or(invalid)?;
                    let (key, value) = obj.iter().next().ok_or(invalid)?;
                    let text = value
                        .as_str()
                        .filter(|s| s.len() <= 2048)
                        .ok_or("Each text or location filter must fit in 2048 bytes")?
                        .to_owned();
                    match key.as_str() {
                        "text" => Block::Text(text),
                        "locations" => Block::Locations(text),
                        _ => return Err("Unknown panel block".into()),
                    }
                }
            });
        }
        Ok(Self {
            title: title.into(),
            blocks,
        })
    }
    fn show(&self, studio: &mut Studio, ui: &mut egui::Ui) {
        ui.add(egui::Label::new(egui::RichText::new(&self.title).heading()).truncate())
            .on_hover_text(&self.title);
        let Some(doc) = &studio.doc else {
            ui.weak("Open a session");
            return;
        };
        let mut chosen = None;
        egui::ScrollArea::vertical().show(ui, |ui| {
            for (index, block) in self.blocks.iter().enumerate() {
                ui.push_id(index, |ui| match block {
                    Block::Text(s) => {
                        ui.label(s);
                    }
                    Block::Session => {
                        ui.label(format!(
                            "{} Hz · {} tracks",
                            doc.sample_rate,
                            doc.tracks.len()
                        ));
                    }
                    Block::Notes => {
                        ui.label(doc.grouping.project_notes.as_ref());
                    }
                    Block::Locations(prefix) => {
                        let mut found = false;
                        for location in doc.locations.iter().filter(|l| l.name.starts_with(prefix))
                        {
                            found = true;
                            let button = format!("{} · {}", location.number, location.name);
                            if ui
                                .button(button)
                                .on_hover_text(&location.comments)
                                .clicked()
                            {
                                chosen = Some(location.clone());
                            }
                        }
                        if !found {
                            ui.weak("No matching memory locations");
                        }
                    }
                });
            }
        });
        if let Some(loc) = chosen {
            studio.recall(&loc);
        }
    }
}

pub(super) struct Panels {
    active: Tab,
    order: Vec<Tab>,
    floating: [bool; 3],
    extension: Option<Extension>,
    load: bool,
}
impl Default for Panels {
    fn default() -> Self {
        Self {
            active: Tab::Clips,
            order: vec![Tab::Clips, Tab::Notes],
            floating: [false; 3],
            extension: None,
            load: false,
        }
    }
}
impl Panels {
    fn install(&mut self, extension: Extension) {
        if self.extension.replace(extension).is_none() {
            self.order.push(Tab::Custom);
        }
        self.dock(Tab::Custom);
    }
    fn title(&self, tab: Tab) -> &str {
        if tab == Tab::Custom
            && let Some(ext) = &self.extension
        {
            return &ext.title;
        }
        tab.label()
    }
    fn dock(&mut self, tab: Tab) {
        self.floating[tab as usize] = false;
        self.active = tab;
    }
    fn detach(&mut self, tab: Tab) {
        self.floating[tab as usize] = true;
        if self.active == tab
            && let Some(next) = self.order.iter().find(|t| !self.floating[**t as usize])
        {
            self.active = *next;
        }
    }
    fn tabs(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            for tab in self.order.clone() {
                if self.floating[tab as usize] {
                    continue;
                }
                let word = match tab {
                    Tab::Clips => "Clips",
                    Tab::Notes => "Notes",
                    Tab::Custom => self.title(tab),
                };
                let button = egui::Button::selectable(self.active == tab, word)
                    .sense(egui::Sense::click_and_drag());
                let response = ui.add(button).on_hover_text(tab.label());
                if response.clicked() {
                    self.active = tab;
                }
                if response.drag_stopped()
                    && let Some(at) = response.interact_pointer_pos()
                {
                    if !ui.max_rect().expand(6.).contains(at)
                        || (at.y - response.rect.center().y).abs() > 28.
                    {
                        self.detach(tab);
                    } else if !response.rect.contains(at) {
                        self.order.retain(|t| *t != tab);
                        if at.x < response.rect.center().x {
                            self.order.insert(0, tab);
                        } else {
                            self.order.push(tab);
                        }
                    }
                }
            }
            ui.menu_button("+", |ui| {
                for tab in self.order.clone() {
                    let selected = self.active == tab && !self.floating[tab as usize];
                    if ui.selectable_label(selected, self.title(tab)).clicked() {
                        self.dock(tab);
                        ui.close();
                    }
                }
                if ui.button("Load Panel…").clicked() {
                    self.load = true;
                    ui.close();
                }
                if self.extension.is_some() && ui.button("Unload Panel").clicked() {
                    self.extension = None;
                    self.order.retain(|t| *t != Tab::Custom);
                    self.floating[Tab::Custom as usize] = false;
                    if self.active == Tab::Custom {
                        self.dock(Tab::Clips);
                    }
                    ui.close();
                }
                if !self.floating[self.active as usize] && ui.button("Detach tab").clicked() {
                    self.detach(self.active);
                    ui.close();
                }
            });
        });
    }
}

impl Studio {
    fn panel_content(&mut self, ui: &mut egui::Ui, tab: Tab, panels: &Panels) {
        match tab {
            Tab::Clips => self.clip_list(ui),
            Tab::Custom => {
                if let Some(ext) = &panels.extension {
                    ext.show(self, ui);
                }
            }
            Tab::Notes => {
                if ui.button("Edit Project Notes").clicked() {
                    self.open_project_notes();
                }
                if let Some(doc) = &self.doc {
                    let notes = doc.grouping.project_notes.as_ref();
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        if notes.is_empty() {
                            ui.weak("No notes yet");
                        } else {
                            ui.add(egui::Label::new(notes).wrap().selectable(true));
                        }
                    });
                }
            }
        }
    }
    pub(super) fn edit_panels(&mut self, ctx: &egui::Context, frame: egui::Frame) {
        let mut panels = std::mem::take(&mut self.panels);
        let mut dock = None;
        let mut target = ctx.available_rect();
        target.min.x = (target.max.x - 90.).max(target.min.x);
        if panels.order.iter().any(|t| !panels.floating[*t as usize]) {
            target = egui::SidePanel::right("clip list")
                .frame(frame)
                .default_width(150.)
                .width_range(81.0..=500.)
                .show(ctx, |ui| {
                    panels.tabs(ui);
                    if !panels.floating[panels.active as usize] {
                        let tab = panels.active;
                        ui.push_id(tab, |ui| self.panel_content(ui, tab, &panels));
                    }
                })
                .response
                .rect;
        }
        for &tab in &panels.order {
            if !panels.floating[tab as usize] {
                continue;
            }
            let mut open = true;
            egui::Window::new(panels.title(tab))
                .id(egui::Id::new(("floating panel", tab)))
                .open(&mut open)
                .default_size(vec2(270., 460.))
                .resizable(true)
                .show(ctx, |ui| {
                    let handle = ui
                        .add(egui::Button::new("Dock to Edit").sense(egui::Sense::click_and_drag()))
                        .on_hover_text("Click or drag to the right side of Edit");
                    let over = handle
                        .interact_pointer_pos()
                        .is_some_and(|at| target.contains(at));
                    if handle.dragged() {
                        let color = ui.visuals().selection.bg_fill.gamma_multiply(if over {
                            0.55
                        } else {
                            0.25
                        });
                        ctx.debug_painter().rect_filled(target, 0., color);
                    }
                    if handle.clicked() || (handle.drag_stopped() && over) {
                        dock = Some(tab);
                    }
                    self.panel_content(ui, tab, &panels);
                });
            if !open {
                dock = Some(tab);
            }
        }
        if let Some(tab) = dock {
            panels.dock(tab);
        }
        if std::mem::take(&mut panels.load)
            && let Some(file) = FileDialog::new().add_filter("Panel", &["json"]).pick_file()
        {
            match Extension::load(&file) {
                Ok(ext) => panels.install(ext),
                Err(e) => self.status = format!("Error · {e}"),
            }
        }
        self.panels = panels;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn floating_notes_and_clips_share_the_session() -> Result<()> {
        let mut w = super::super::tools::tests::Window::new()?;
        w.studio.show.clips = true;
        w.studio.doc.as_mut().unwrap().locations = vec![brotools_engine::Location {
            number: 1,
            name: "Cue".into(),
            start: 3,
            ..Default::default()
        }];
        let before = w.studio.doc.clone();
        let ctx = egui::Context::default();
        let frame = |studio: &mut Studio, events| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    vec2(1024., 720.),
                )),
                events,
                ..Default::default()
            };
            ctx.run(input, |ctx| studio.edit_panels(ctx, egui::Frame::NONE))
        };
        let gesture = |studio: &mut Studio, word: &str, to: Option<egui::Pos2>| -> Result<()> {
            frame(studio, vec![]);
            frame(studio, vec![]);
            let pos = frame(studio, vec![])
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(t) if t.galley.text() == word => Some(t.pos + vec2(4., 5.)),
                    _ => None,
                })
                .ok_or_else(|| format!("missing {word}"))?;
            frame(studio, vec![egui::Event::PointerMoved(pos)]);
            for pressed in [true, false] {
                let pos = if !pressed && let Some(end) = to {
                    frame(studio, vec![egui::Event::PointerMoved(end)]);
                    end
                } else {
                    pos
                };
                frame(
                    studio,
                    vec![egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: Default::default(),
                    }],
                );
            }
            Ok(())
        };
        gesture(&mut w.studio, "Notes", None)?;
        assert_eq!(w.studio.panels.active, Tab::Notes);
        w.studio.panels.detach(Tab::Notes);
        gesture(&mut w.studio, "Dock to Edit", Some(egui::pos2(610., 350.)))?;
        assert_eq!(w.studio.panels.floating, [false, true, false]);
        gesture(&mut w.studio, "Dock to Edit", Some(egui::pos2(995., 350.)))?;
        assert_eq!(w.studio.panels.floating, [false, false, false]);
        w.studio.panels.detach(Tab::Notes);
        gesture(&mut w.studio, "Dock to Edit", None)?;
        assert_eq!(w.studio.panels.floating, [false, false, false]);
        assert_eq!(w.studio.panels.active, Tab::Notes);
        let file = tempfile::NamedTempFile::new()?;
        std::fs::write(file.path(),br#"{"version":1,"title":"Session cues","blocks":["session","notes",{"locations":""},{"text":"Choose a cue"}]}"#)?;
        picker::FOLDER.set(Some(Some(file.path().into())));
        w.studio.panels.load = true;
        let _ = frame(&mut w.studio, vec![]);
        assert_eq!(w.studio.panels.active, Tab::Custom);
        gesture(&mut w.studio, "Notes", None)?;
        gesture(&mut w.studio, "Session cues", None)?;
        assert_eq!(w.studio.panels.active, Tab::Custom);
        gesture(&mut w.studio, "1 · Cue", None)?;
        assert_eq!(w.studio.cursor, 3);
        assert_eq!(w.studio.doc, before);
        Ok(())
    }
    #[test]
    fn panels_reject_unknown_commands_and_replace_only_the_custom_tab() -> Result<()> {
        assert!(
            Extension::parse(br#"{"version":1,"title":"x","blocks":[{"command":"play"}]}"#)
                .is_err()
        );
        let mut panels = Panels::default();
        let data=br#"{"version":1,"title":"Takes","blocks":["session","notes",{"text":"Select a cue"},{"locations":"Take"}]}"#;
        panels.install(Extension::parse(data)?);
        panels.detach(Tab::Custom);
        assert_eq!(panels.active, Tab::Clips);
        panels.install(Extension::parse(
            br#"{"version":1,"title":"Details","blocks":["session"]}"#,
        )?);
        assert_eq!(panels.order.len(), 3);
        assert_eq!(panels.title(panels.active), "Details");
        assert!(!panels.floating[2]);
        Ok(())
    }
    #[test]
    fn a_detached_tab_has_one_home_and_docking_selects_it() {
        let mut panels = Panels::default();
        panels.detach(Tab::Clips);
        assert_eq!(panels.active, Tab::Notes);
        panels.detach(Tab::Notes);
        assert_eq!(panels.floating, [true, true, false]);
        panels.dock(Tab::Notes);
        assert_eq!(panels.active, Tab::Notes);
        assert_eq!(panels.floating, [true, false, false]);
        panels.dock(Tab::Clips);
        assert_eq!(panels.active, Tab::Clips);
        assert_eq!(panels.floating, [false, false, false]);
    }
}
