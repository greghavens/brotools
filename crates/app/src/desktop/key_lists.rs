//! User-facing shortcut lists and named snapshots of the key assignments.
use super::*;
#[derive(Default)]
pub(super) struct Options {
    sort: usize,
    descending: bool,
    pub tag: String,
    name: String,
    presets: Vec<PathBuf>,
}
impl Own {
    pub(super) fn tag(&self, n: usize) -> &str {
        self.tags.get(&n).map_or("", String::as_str)
    }
}
const ORDERS: [&str; 5] = ["Original", "Place", "Command", "Key", "Tags"];
impl Options {
    pub(super) fn order(&self, studio: &Studio, found: &mut [usize]) {
        let own = &studio.preferences.keys;
        if self.sort != 0 {
            found.sort_by_cached_key(|&n| match self.sort {
                1 => ALL[n].place.to_lowercase(),
                2 => studio.command_label(&ALL[n]).to_lowercase(),
                3 => own
                    .of(n)
                    .map(Chord::shown)
                    .unwrap_or_default()
                    .to_lowercase(),
                _ => own.tag(n).to_lowercase(),
            });
        }
        if self.descending {
            found.reverse();
        }
    }
}
#[cfg(test)]
#[test]
fn named_shortcut_sets_and_reports() -> Result<()> {
    let mut studio = Studio::default();
    let dir = tempfile::tempdir()?;
    studio.preferences.file = Some(dir.path().join("prefs.json"));
    let tag = "=test, \"vocal\" <&>";
    studio.change_key(|own| {
        own.tags.insert(0, tag.into());
        own.tags.insert(1, "zulu".into());
    });
    studio.keys.search = "vocal".into();
    assert_eq!(studio.keys_found(), [0]);
    studio.keys.search.clear();
    studio.keys.lists.sort = 4;
    studio.keys.lists.descending = true;
    assert_eq!(&studio.keys_found()[..2], &[1, 0]);
    assert!(list(&studio, &[0], "csv").contains(r#"'=test, ""vocal"" <&>"#));
    for format in ["xml", "html"] {
        let body = list(&studio, &[0], format);
        assert!(body.contains("&lt;&amp;&gt;") && !body.contains("zulu"));
    }
    studio.preferences.usual.effects_keys = true;
    studio.keys.search = "Clip Effects Preset".into();
    let hits = studio.keys_found();
    assert_eq!(hits.len(), 5);
    let body = list(&studio, &hits, "csv");
    assert!(body.contains("Clip Effects Preset 1") && !body.contains("Zoom Preset"));
    assert!(
        hits.into_iter()
            .all(|n| ALL[n].name.starts_with("Zoom Preset "))
    );
    studio.keys.search.clear();
    studio.keys.lists.name = "../bad".into();
    assert!(studio.save_keys_as().is_err());
    studio.keys.lists.name = "Mix 1".into();
    studio.save_keys_as()?;
    let path = studio.keys.lists.presets[0].clone();
    studio.keep_keys(Own::default());
    assert!(studio.save_keys_as().is_err());
    studio.import_keys(&path)?;
    assert_eq!(studio.preferences.keys.tag(0), tag);
    Ok(())
}
fn escaped(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}
fn csv(value: &str) -> String {
    let prefix = if value.trim_start().starts_with(['=', '+', '-', '@']) {
        "'"
    } else {
        ""
    };
    format!("\"{prefix}{}\"", value.replace('"', "\"\""))
}
fn list(studio: &Studio, rows: &[usize], format: &str) -> String {
    let own = &studio.preferences.keys;
    let mut out=match format{
        "html"=>"<!doctype html><meta charset=\"utf-8\"><title>Keyboard Shortcuts</title><table><tr><th>Place</th><th>Command</th><th>Key</th><th>Tags</th></tr>\n",
        "xml"=>"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<shortcuts>\n",
        _=>"Place,Command,Key,Tags\r\n",
    }.to_owned();
    for &n in rows {
        let key = own.of(n).map(Chord::shown).unwrap_or_default();
        let label = studio.command_label(&ALL[n]);
        let fields = [ALL[n].place, label.as_str(), key.as_str(), own.tag(n)];
        let [place, name, key, tags] = fields.map(escaped);
        out += &match format {
            "html" => {
                format!("<tr><td>{place}</td><td>{name}</td><td>{key}</td><td>{tags}</td></tr>\n")
            }
            "xml" => format!(
                "<shortcut><place>{place}</place><command>{name}</command><key>{key}</key><tags>{tags}</tags></shortcut>\n"
            ),
            _ => fields.map(csv).join(",") + "\r\n",
        };
    }
    out + match format {
        "html" => "</table>\n",
        "xml" => "</shortcuts>\n",
        _ => "",
    }
}
fn save_new(path: &Path, bytes: &[u8]) -> Result<()> {
    let folder = path.parent().ok_or("choose a folder")?;
    let mut tmp = tempfile::NamedTempFile::new_in(folder)?;
    std::io::Write::write_all(&mut tmp, bytes)?;
    tmp.as_file().sync_all()?;
    tmp.persist_noclobber(path)?;
    Ok(())
}
impl Studio {
    fn key_folder(&self) -> Result<PathBuf> {
        let parent = self
            .preferences
            .file
            .as_deref()
            .and_then(Path::parent)
            .ok_or("no preferences folder")?;
        Ok(parent.join("Keyboard Shortcuts"))
    }
    pub(super) fn find_key_presets(&mut self) {
        let mut files = Vec::new();
        if let Ok(dir) = self.key_folder()
            && let Ok(entries) = std::fs::read_dir(dir)
        {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().is_some_and(|x| x == "json")
                    && entry.file_type().is_ok_and(|t| t.is_file())
                {
                    files.push(path);
                }
            }
        }
        files.sort();
        self.keys.lists.presets = files;
    }
    fn save_keys_as(&mut self) -> Result<String> {
        let name = self.keys.lists.name.trim();
        if name.is_empty()
            || !name
                .chars()
                .all(|c| c.is_alphanumeric() || " -_".contains(c))
        {
            return Err("use letters, numbers, spaces, hyphens or underscores".into());
        }
        let dir = self.key_folder()?;
        std::fs::create_dir_all(&dir)?;
        let path = dir.join(format!("{name}.json"));
        let data = serde_json::to_vec(&self.preferences.keys.write())?;
        if data.len() > 1 << 20 {
            return Err("shortcut preset is too large".into());
        }
        save_new(&path, &data)?;
        self.find_key_presets();
        Ok("Saved preset".into())
    }
    pub(super) fn key_options(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let options = &mut self.keys.lists;
            egui::ComboBox::from_id_salt("order keys")
                .selected_text(ORDERS[options.sort])
                .show_ui(ui, |ui| {
                    for (n, label) in ORDERS.iter().enumerate() {
                        ui.selectable_value(&mut options.sort, n, *label);
                    }
                });
            ui.toggle_value(&mut options.descending, "Reverse");
            ui.add_enabled(
                self.keys.picked.is_some(),
                egui::TextEdit::singleline(&mut options.tag)
                    .desired_width(140.)
                    .char_limit(128)
                    .hint_text("Tags"),
            );
            if ui
                .add_enabled(self.keys.picked.is_some(), egui::Button::new("Set Tags"))
                .clicked()
                && let Some(n) = self.keys.picked
            {
                let tag = options.tag.trim().to_owned();
                if !tag.chars().any(char::is_control) {
                    self.change_key(|own| {
                        if tag.is_empty() {
                            own.tags.remove(&n);
                        } else {
                            own.tags.insert(n, tag);
                        }
                    });
                }
            }
            ui.menu_button("Presets", |ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.keys.lists.name)
                        .hint_text("Preset name")
                        .char_limit(48),
                );
                if ui.button("Save New").clicked() {
                    self.keys.told = self
                        .save_keys_as()
                        .unwrap_or_else(|e| format!("Error · {e}"));
                    ui.close();
                }
                let mut load = None;
                egui::ScrollArea::vertical()
                    .max_height(220.)
                    .show(ui, |ui| {
                        for path in &self.keys.lists.presets {
                            if let Some(name) = path.file_stem().and_then(|s| s.to_str())
                                && ui.button(name).clicked()
                            {
                                load = Some(path.clone());
                                ui.close();
                            }
                        }
                    });
                if let Some(path) = load {
                    self.keys.told = self
                        .import_keys(&path)
                        .unwrap_or_else(|e| format!("Error · {e}"));
                }
            });
            ui.menu_button("Export List", |ui| {
                for ext in ["html", "xml", "csv"] {
                    if ui.button(ext.to_uppercase()).clicked() {
                        ui.close();
                        if let Some(mut path) = FileDialog::new()
                            .add_filter(ext, &[ext])
                            .set_file_name(format!("Shortcuts.{ext}"))
                            .save_file()
                        {
                            path.set_extension(ext);
                            let body = list(self, &self.keys_found(), ext);
                            self.keys.told = match save_new(&path, body.as_bytes()) {
                                Ok(()) => format!("Exported to {}", path.display()),
                                Err(e) => format!("Error · {e}"),
                            };
                        }
                    }
                }
            });
        });
    }
}
