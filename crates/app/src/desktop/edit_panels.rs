//! Docked and floating panels share the same session and selection.
use super::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
enum Tab {
    #[default]
    Clips,
    Notes,
}
impl Tab {
    fn label(self) -> &'static str {
        match self {
            Self::Clips => "Clip List",
            Self::Notes => "Project Notes",
        }
    }
    fn other(self) -> Self {
        match self {
            Self::Clips => Self::Notes,
            Self::Notes => Self::Clips,
        }
    }
}

#[derive(Default)]
pub(super) struct Panels {
    active: Tab,
    first: Tab,
    floating: [bool; 2],
}

impl Panels {
    fn dock(&mut self, tab: Tab) {
        self.floating[tab as usize] = false;
        self.active = tab;
    }
    fn detach(&mut self, tab: Tab) {
        self.floating[tab as usize] = true;
        if self.active == tab {
            self.active = tab.other();
        }
    }
    fn tabs(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            for tab in [self.first, self.first.other()] {
                if self.floating[tab as usize] {
                    continue;
                }
                let word = if tab == Tab::Clips { "Clips" } else { "Notes" };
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
                        self.first = if at.x < response.rect.center().x {
                            tab
                        } else {
                            tab.other()
                        };
                    }
                }
            }
            ui.menu_button("+", |ui| {
                for tab in [Tab::Clips, Tab::Notes] {
                    let selected = self.active == tab && !self.floating[tab as usize];
                    if ui.selectable_label(selected, tab.label()).clicked() {
                        self.dock(tab);
                        ui.close();
                    }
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
    fn panel_content(&mut self, ui: &mut egui::Ui, tab: Tab) {
        match tab {
            Tab::Clips => self.clip_list(ui),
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
        if panels.floating != [true; 2] {
            egui::SidePanel::right("clip list")
                .frame(frame)
                .default_width(150.)
                .width_range(81.0..=500.)
                .show(ctx, |ui| {
                    panels.tabs(ui);
                    if !panels.floating[panels.active as usize] {
                        let tab = panels.active;
                        ui.push_id(tab, |ui| self.panel_content(ui, tab));
                    }
                });
        }
        for tab in [Tab::Clips, Tab::Notes] {
            if !panels.floating[tab as usize] {
                continue;
            }
            let mut open = true;
            egui::Window::new(tab.label())
                .id(egui::Id::new(("floating panel", tab)))
                .open(&mut open)
                .default_size(vec2(270., 460.))
                .resizable(true)
                .show(ctx, |ui| {
                    if ui.button("Dock to Edit").clicked() {
                        dock = Some(tab);
                    }
                    self.panel_content(ui, tab);
                });
            if !open {
                dock = Some(tab);
            }
        }
        if let Some(tab) = dock {
            panels.dock(tab);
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
        let before = w.studio.doc.clone();
        w.frame(vec![]);
        let notes = w.word("Notes").ok_or("missing panel tab")?;
        w.hit(notes + vec2(4., 5.), egui::PointerButton::Primary);
        assert_eq!(w.studio.panels.active, Tab::Notes);
        w.studio.panels.detach(Tab::Notes);
        w.frame(vec![]);
        assert!(w.word("Edit Project Notes").is_some());
        let dock = w.word("Dock to Edit").ok_or("missing dock button")?;
        w.hit(dock + vec2(4., 5.), egui::PointerButton::Primary);
        assert_eq!(w.studio.panels.floating, [false, false]);
        assert_eq!(w.studio.panels.active, Tab::Notes);
        assert_eq!(w.studio.doc, before);
        Ok(())
    }
    #[test]
    fn a_detached_tab_has_one_home_and_docking_selects_it() {
        let mut panels = Panels::default();
        panels.detach(Tab::Clips);
        assert_eq!(panels.active, Tab::Notes);
        panels.detach(Tab::Notes);
        assert_eq!(panels.floating, [true, true]);
        panels.dock(Tab::Notes);
        assert_eq!(panels.active, Tab::Notes);
        assert_eq!(panels.floating, [true, false]);
        panels.dock(Tab::Clips);
        assert_eq!(panels.active, Tab::Clips);
        assert_eq!(panels.floating, [false, false]);
    }
}
