//! Local planning only. This editor has no transport or device handle.
use super::super::{FileDialog, egui, picker};
use brotools_engine::Result;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, fs::File, io::Read, path::Path};

const COUNT: usize = 48;
const LIMIT: u64 = 128 * 1024;

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Assignment {
    name: String,
    target: String,
    byte: String,
}
#[derive(Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
enum Protocol {
    #[default]
    AutoEdit,
    Punch,
}
#[derive(Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
enum Mode {
    #[default]
    Insert,
    Assemble,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Profile {
    version: u8,
    name: String,
    machine_id: String,
    protocol: Protocol,
    mode: Mode,
    buttons: Vec<Assignment>,
}
impl Default for Profile {
    fn default() -> Self {
        Self {
            version: 1,
            name: String::new(),
            machine_id: String::new(),
            protocol: Protocol::default(),
            mode: Mode::default(),
            buttons: vec![Assignment::default(); COUNT],
        }
    }
}

fn hex(value: &str, digits: usize) -> bool {
    value.len() == digits && value.bytes().all(|c| c.is_ascii_hexdigit())
}
fn text(value: &str) -> bool {
    !value.trim().is_empty() && value.chars().count() <= 64 && !value.chars().any(char::is_control)
}
impl Profile {
    fn check(&self) -> Result<()> {
        if self.version != 1 || self.buttons.len() != COUNT {
            return Err("Expected a version 1 profile with 48 buttons".into());
        }
        if !text(&self.name) || !hex(&self.machine_id, 4) {
            return Err("Enter a profile name and a four-digit hexadecimal machine ID".into());
        }
        let mut targets = BTreeSet::new();
        let mut codes = BTreeSet::new();
        for (i, b) in self.buttons.iter().enumerate() {
            if b == &Assignment::default() {
                continue;
            }
            let n = i + 1;
            if !text(&b.name) || !text(&b.target) || !hex(&b.byte, 2) {
                return Err(format!(
                    "Button {n} needs a name, deck track and two hexadecimal digits"
                )
                .into());
            }
            if !targets.insert(b.target.trim().to_lowercase())
                || !codes.insert(b.byte.to_ascii_uppercase())
            {
                return Err(format!("Button {n} repeats a deck track or byte").into());
            }
        }
        if codes.is_empty() {
            return Err("Map at least one button".into());
        }
        Ok(())
    }
    fn read(path: &Path) -> Result<Self> {
        let file = File::open(path)?;
        if !file.metadata()?.is_file() {
            return Err("Choose a profile file".into());
        }
        let mut data = Vec::new();
        file.take(LIMIT + 1).read_to_end(&mut data)?;
        if data.len() as u64 > LIMIT {
            return Err("Profile exceeds 128 KiB".into());
        }
        let profile: Self = serde_json::from_slice(&data)?;
        profile.check()?;
        Ok(profile)
    }
    fn save(&self, path: &Path) -> Result<()> {
        self.check()?;
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let mut f = tempfile::NamedTempFile::new_in(parent)?;
        serde_json::to_writer_pretty(&mut f, self)?;
        f.as_file().sync_all()?;
        f.persist_noclobber(path)?;
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct Editor {
    pub open: bool,
    draft: Profile,
    clean: Profile,
    status: String,
}

impl Editor {
    fn confirm(&self) -> bool {
        self.draft == self.clean
            || picker::ask(
                "Discard changes?",
                "Discard unsaved deck profile edits?".into(),
            ) == rfd::MessageDialogResult::Yes
    }
    fn load(&mut self, profile: Profile) {
        self.clean = profile.clone();
        self.draft = profile;
        self.status.clear();
    }
    pub fn show(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if ui.button("Back to MMC").clicked() {
                self.open = false;
            }
            if ui.button("New").clicked() && self.confirm() {
                self.load(Profile::default());
            }
            if ui.button("Open…").clicked()
                && let Some(path) = FileDialog::new()
                    .add_filter("Deck profile", &["json"])
                    .pick_file()
                && self.confirm()
            {
                match Profile::read(&path) {
                    Ok(loaded) => self.load(loaded),
                    Err(e) => self.status = e.to_string(),
                }
            }
            if ui
                .add_enabled(self.draft.check().is_ok(), egui::Button::new("Save As…"))
                .clicked()
                && let Some(path) = FileDialog::new().set_file_name("deck.json").save_file()
            {
                match self.draft.save(&path) {
                    Ok(()) => {
                        self.clean = self.draft.clone();
                        self.status = format!("Saved {}", path.display());
                    }
                    Err(e) => self.status = e.to_string(),
                }
            }
            if self.clean != self.draft {
                ui.label("Unsaved");
            }
        });
        ui.label("Offline 9-pin profile. No commands are sent. Use values from your deck manual.");
        let p = &mut self.draft;
        ui.horizontal(|ui| {
            ui.label("Name");
            ui.add(
                egui::TextEdit::singleline(&mut p.name)
                    .char_limit(64)
                    .desired_width(190.),
            );
            ui.label("Machine ID (hex)");
            ui.add(
                egui::TextEdit::singleline(&mut p.machine_id)
                    .char_limit(4)
                    .desired_width(58.),
            );
        });
        ui.horizontal(|ui| {
            ui.selectable_value(&mut p.protocol, Protocol::AutoEdit, "Auto Edit");
            ui.selectable_value(&mut p.protocol, Protocol::Punch, "Punch In/Out");
            ui.separator();
            ui.selectable_value(&mut p.mode, Mode::Insert, "Insert");
            ui.selectable_value(&mut p.mode, Mode::Assemble, "Assemble");
        });
        ui.label("Leave unused rows completely blank.");
        egui::ScrollArea::vertical()
            .max_height(220.)
            .show(ui, |ui| {
                egui::Grid::new("offline deck map")
                    .striped(true)
                    .show(ui, |ui| {
                        for label in ["Button", "Name", "Deck track", "Hex byte", ""] {
                            ui.strong(label);
                        }
                        ui.end_row();
                        for (i, row) in p.buttons.iter_mut().enumerate() {
                            ui.label((i + 1).to_string());
                            ui.add(
                                egui::TextEdit::singleline(&mut row.name)
                                    .char_limit(64)
                                    .desired_width(140.),
                            );
                            ui.add(
                                egui::TextEdit::singleline(&mut row.target)
                                    .char_limit(64)
                                    .desired_width(124.),
                            );
                            ui.add(
                                egui::TextEdit::singleline(&mut row.byte)
                                    .char_limit(2)
                                    .desired_width(46.),
                            );
                            if ui.button("Clear").clicked() {
                                *row = Assignment::default();
                            }
                            ui.end_row();
                        }
                    });
            });
        if let Err(e) = p.check() {
            ui.label(e.to_string());
        }
        if !self.status.is_empty() {
            ui.label(&self.status);
        }
    }
}

#[test]
fn profile_keeps_sparse_assignments_without_overwriting_existing_files() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("deck.json");
    let mut p = Profile {
        name: "Room".into(),
        machine_id: "A070".into(),
        mode: Mode::Assemble,
        protocol: Protocol::Punch,
        ..Profile::default()
    };
    assert!(p.check().is_err());
    p.buttons[47] = Assignment {
        name: "Last".into(),
        target: "Digital 8".into(),
        byte: "1a".into(),
    };
    p.save(&file)?;
    let original = p.clone();
    p.name = "Other".into();
    assert!(p.save(&file).is_err());
    assert!(Profile::read(&file)? == original);
    p.buttons[0] = Assignment {
        name: "First".into(),
        target: "Digital 1".into(),
        byte: "1A".into(),
    };
    assert!(p.check().is_err());
    p.buttons[0].byte = "01".into();
    p.check()?;
    p.buttons[0].target = " digital 8 ".into();
    assert!(p.check().is_err());
    p.buttons[0].byte = "ZZ".into();
    assert!(p.check().is_err());
    p.buttons.pop();
    assert!(p.check().is_err());
    Ok(())
}
