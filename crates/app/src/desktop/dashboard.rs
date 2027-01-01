//! Start a local project without opening a session first.
use super::*;

#[derive(Default)]
pub(super) struct Dashboard {
    pub open: bool,
    tab: usize,
    query: String,
    tour: usize,
    step: usize,
}

const TOURS: [(&str, [(&str, &str); 3]); 3] = [
    (
        "Record audio",
        [
            (
                "Create a session",
                "Choose New Session. Pick a folder, name the project and select the sample rate used by your interface.",
            ),
            (
                "Set the input",
                "Create an audio track, choose the interface input and click Record Enable. Check its meter before starting.",
            ),
            (
                "Record and listen",
                "Press F12 to record. Stop with Space, return to the start and play the take. Save the session.",
            ),
        ],
    ),
    (
        "Edit MIDI",
        [
            (
                "Add notes",
                "Drop a MIDI file onto the start page or create an instrument track in a new session.",
            ),
            (
                "Open the editor",
                "Select the instrument track and choose Window → MIDI Editor. Use the Pencil to add a note and the Grabber to move it.",
            ),
            (
                "Compare a change",
                "Choose Event → MIDI Real-Time Properties. Try Transpose, then choose Clear to return to the original notes.",
            ),
        ],
    ),
    (
        "Make a mix",
        [
            (
                "Open your material",
                "Open a session or import audio files. Press Space to start or stop playback.",
            ),
            (
                "Balance the tracks",
                "Open the Mix window. Set each fader while listening to the other tracks. Use Solo to isolate a track.",
            ),
            (
                "Export the mix",
                "Select a time range and choose File → Bounce Mix. Choose the format and destination, then listen to the exported file.",
            ),
        ],
    ),
];

impl Studio {
    pub(super) fn remember_project(&mut self, path: &std::path::Path) {
        if !path.is_absolute() || path.to_str().is_none() {
            return;
        }
        let recent = &mut self.preferences.recent;
        if recent.first().is_some_and(|p| p == path) {
            return;
        }
        recent.retain(|p| p != path);
        recent.insert(0, path.to_owned());
        recent.truncate(12);
        self.save_recent();
    }
    fn save_recent(&mut self) {
        if self.preferences.file.is_some() {
            self.keep_preference(
                "dashboard",
                "recent",
                serde_json::json!(self.preferences.recent),
            );
        }
    }
    pub(super) fn dashboard_window(&mut self, ctx: &egui::Context) {
        if !self.dashboard.open {
            return;
        }
        let mut open = true;
        egui::Window::new("Dashboard")
            .open(&mut open)
            .default_size([640., 420.])
            .show(ctx, |ui| self.dashboard_page(ui));
        self.dashboard.open &= open;
    }
    pub(super) fn dashboard_page(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical().id_salt("dashboard scroll").show(ui,|ui|{
            ui.add_space(12.);
            ui.horizontal(|ui|{
                ui.add_space(14.);
                ui.vertical(|ui|{
                    ui.set_max_width((ui.available_width()-16.).clamp(180.,800.));
                    ui.label(RichText::new("Bro Tools").size(26.).strong().color(ACCENT));
                    ui.label("Start a session or drop audio, MIDI or a session file here.");
                    ui.add_space(8.);
                    ui.horizontal_wrapped(|ui|{
                        if ui.button("New Session…").clicked(){self.dashboard.open=false;self.new_session();}
                        if ui.button("Open Session…").clicked(){self.dashboard.open=false;self.open();}
                        if ui.button("Import Audio…").clicked(){self.dashboard.open=false;self.import(false);}
                    });
                    ui.add_space(10.);
                    ui.horizontal_wrapped(|ui|{
                        for (i,title) in ["Recent","Local Projects","Getting Started","Guided Tours"].iter().enumerate(){
                            ui.selectable_value(&mut self.dashboard.tab,i,*title);
                        }
                    });
                    ui.separator();
                    match self.dashboard.tab {
                        0 => self.recent_projects(ui),
                        1 => {
                            ui.label("Browse local folders, search for session files and audition media in Workspace.");
                            if ui.button("Open Workspace").clicked(){
                                self.dashboard.open=false;
                                if !self.workspace.open || self.workspace.behind {self.turn_workspace();}
                            }
                        }
                        2 => {
                            ui.heading("First session");
                            ui.label("Use New Session for a blank project or a template. Choose a dedicated folder for the session and its media.");
                            ui.label("Drag audio files into the Edit window to create tracks. Press Space to play and stop. Use File → Save to keep your edits.");
                            ui.label("Session Search finds commands and items in the open session.");
                            if ui.button("Session Search").clicked(){self.dashboard.open=false;self.open_search();}
                        }
                        _=>self.dashboard.guide(ui),
                    }
                });
            });
        });
    }
    fn recent_projects(&mut self, ui: &mut egui::Ui) {
        if self.preferences.recent.is_empty() {
            ui.label("Sessions you open or create will appear here.");
            return;
        }
        ui.add(
            egui::TextEdit::singleline(&mut self.dashboard.query)
                .hint_text("Filter by name or folder"),
        );
        let search = self.dashboard.query.trim().to_lowercase();
        let mut chosen = None;
        let mut count = 0;
        for path in &self.preferences.recent {
            if !path.to_string_lossy().to_lowercase().contains(&search) {
                continue;
            }
            count += 1;
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            let folder = path.parent().unwrap_or(path);
            if ui
                .selectable_label(false, format!("{name}   ·   {}", folder.display()))
                .clicked()
            {
                chosen = Some(path.clone());
            }
        }
        if count == 0 {
            ui.label("No matching sessions.");
        }
        if ui
            .button("Clear Recent List")
            .on_hover_text("Only removes shortcuts from this list")
            .clicked()
        {
            self.preferences.recent.clear();
            self.dashboard.query.clear();
            self.save_recent();
        }
        if let Some(path) = chosen {
            self.dashboard.open = false;
            self.action(Action::Open(path));
        }
    }
}
impl Dashboard {
    fn guide(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            for (i, (name, _)) in TOURS.iter().enumerate() {
                if ui.selectable_value(&mut self.tour, i, *name).changed() {
                    self.step = 0;
                }
            }
        });
        let pages = &TOURS[self.tour].1;
        let (title, text) = pages[self.step];
        ui.heading(title);
        ui.label(text);
        ui.horizontal(|ui| {
            if ui
                .add_enabled(self.step > 0, egui::Button::new("Back"))
                .clicked()
            {
                self.step -= 1;
            }
            ui.label(format!("{} / {}", self.step + 1, pages.len()));
            if self.step + 1 < pages.len() {
                if ui.button("Next").clicked() {
                    self.step += 1;
                }
            } else if ui.button("Finish").clicked() {
                self.step = 0;
                self.tab = 0;
            }
        });
    }
}
