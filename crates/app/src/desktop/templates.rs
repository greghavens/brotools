//! Session templates: complete copies of a session to begin new ones from.
//! Those in the root settings folder are offered by the New Session dialog.
use super::*;
use std::collections::BTreeMap;
use std::sync::Arc;

pub(super) const SUFFIX: &str = "brotoolst";
const FOLDER: &str = "Session Templates";
const FIRST: &str = "My Templates";

/// The folder of all templates. It lies beside the usual plug-in settings, and
/// inside a settings folder the user chose.
fn home(root: &Path) -> PathBuf {
    let usual = root.file_name().is_some_and(|n| n == "Plug-In Settings");
    let base = root.parent().filter(|_| usual).unwrap_or(root);
    base.join(FOLDER)
}
/// Templates by category, each with its name and file.
pub(super) type Shelf = BTreeMap<String, Vec<(String, PathBuf)>>;

pub(super) fn is_template(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case(SUFFIX))
}
/// The template inside a folder made by `save`.
fn inside(folder: &Path) -> Option<PathBuf> {
    let files = std::fs::read_dir(folder).ok()?;
    files.flatten().map(|f| f.path()).find(|p| is_template(p))
}
pub(super) fn shelf(root: &Path) -> Shelf {
    let folders = |at: &Path| -> Vec<(String, PathBuf)> {
        let Ok(all) = std::fs::read_dir(at) else {
            return vec![];
        };
        let all = all.flatten().map(|f| f.path()).filter(|p| p.is_dir());
        let named = all.filter_map(|p| Some((p.file_name()?.to_str()?.to_owned(), p)));
        // A copy under way has a hidden folder.
        let mut named: Vec<_> = named.filter(|(name, _)| !name.starts_with('.')).collect();
        named.sort();
        named
    };
    let categories = folders(&home(root)).into_iter();
    categories
        .map(|(category, at)| {
            let all = folders(&at).into_iter();
            let all = all.filter_map(|(name, at)| Some((name, inside(&at)?)));
            (category, all.collect())
        })
        .collect()
}
/// A name that every system accepts for a file.
pub(super) fn file_name(name: &str) -> Result<&str> {
    let name = name.trim();
    let odd = |c: char| c.is_control() || r#"\/:*?"<>|"#.contains(c);
    if name.is_empty() || name.starts_with('.') || name.ends_with('.') || name.contains(odd) {
        return Err("this name cannot be used for a file".into());
    }
    Ok(name)
}
/// The session with no clips and no notes. Tempo, meter, markers, routing,
/// plug-ins and the recordings that plug-ins use stay.
fn emptied(doc: &Session) -> Session {
    let mut doc = doc.clone();
    doc.minimum_frames = None;
    doc.loose.clear();
    for track in &mut doc.tracks {
        track.clips.clear();
        track.frozen = None;
        if let Some(midi) = &mut track.midi {
            let kept = midi.events.iter().filter(|e| e.status == 0xff).cloned();
            midi.events = Arc::new(kept.collect());
        }
    }
    doc
}
/// Copy a session and all it needs into a new folder, as a template.
fn save(doc: &Session, from: &Path, to: &Path, pool: Option<&MediaPool>) -> Result<PathBuf> {
    let name = to.file_name().and_then(|n| n.to_str());
    let name = name.ok_or("type a name for the template")?;
    doc.collect_as(from, to, &format!("{name}.{SUFFIX}"), None, pool)
}
/// Begin a session from a template, in a folder that does not exist yet.
pub(super) fn begin(template: &Path, folder: &Path, name: &str) -> Result<PathBuf> {
    let name = format!("{name}.brotools");
    Session::load(template)?.collect_as(template, folder, &name, None, None)
}

/// What the Save Session Template dialog holds.
pub(super) struct Saving {
    /// In the settings folder, or anywhere.
    install: bool,
    category: String,
    /// A category being typed.
    fresh: Option<String>,
    name: String,
    media: bool,
    shelf: Shelf,
    pub error: String,
}
impl Saving {
    pub fn show(&mut self, ui: &mut egui::Ui) {
        ui.set_width(313.);
        ui.heading("Save Session Template");
        skin::radio_value(ui, &mut self.install, true, "Install template in system");
        ui.add_enabled_ui(self.install, |ui| {
            egui::Grid::new("template").num_columns(2).show(ui, |ui| {
                ui.label("Category:");
                if let Some(typed) = &mut self.fresh {
                    let edit = egui::TextEdit::singleline(typed).hint_text("New category");
                    ui.add(edit.desired_width(207.));
                } else {
                    egui::ComboBox::from_id_salt("category")
                        .width(207.)
                        .selected_text(&self.category)
                        .show_ui(ui, |ui| {
                            for name in self.shelf.keys() {
                                ui.selectable_value(&mut self.category, name.clone(), name);
                            }
                            ui.separator();
                            if ui.button("Add Category…").clicked() {
                                self.fresh = Some(String::new());
                                ui.close();
                            }
                        });
                }
                ui.end_row();
                ui.label("Name:");
                ui.horizontal(|ui| {
                    let edit = egui::TextEdit::singleline(&mut self.name);
                    ui.add(edit.desired_width(180.));
                    let there = self.shelf.get(&self.category).filter(|t| !t.is_empty());
                    ui.add_enabled_ui(self.fresh.is_none() && there.is_some(), |ui| {
                        ui.menu_button("⏷", |ui| {
                            for (name, _) in there.into_iter().flatten() {
                                if ui.button(name).clicked() {
                                    self.name = name.clone();
                                    ui.close();
                                }
                            }
                        });
                    });
                });
                ui.end_row();
            });
        });
        let words = "Select location for template…";
        skin::radio_value(ui, &mut self.install, false, words);
        ui.checkbox(&mut self.media, "Include media");
        if !self.error.is_empty() {
            ui.colored_label(C::LIGHT_RED, &self.error);
        }
    }
    /// The folder to write, below the settings folder, and whether its category
    /// is new.
    fn place(&self, root: &Path) -> Result<(PathBuf, bool)> {
        if root.as_os_str().is_empty() {
            return Err("there is no settings folder".into());
        }
        let category = file_name(self.fresh.as_deref().unwrap_or(&self.category))?;
        let folder = home(root).join(category);
        let to = folder.join(file_name(&self.name)?);
        if to.try_exists()? {
            return Err("a template with this name exists, choose another name".into());
        }
        let fresh = !folder.try_exists()?;
        std::fs::create_dir_all(&folder)?;
        Ok((to, fresh))
    }
}

impl Studio {
    pub(super) fn save_as_template(&mut self) {
        if self.doc.is_none() {
            return;
        }
        let mut shelf = shelf(self.rack.shelf.root());
        if shelf.is_empty() {
            shelf.insert(FIRST.into(), vec![]);
        }
        let name = self.path.file_stem().unwrap_or_default();
        self.dialog = Some(dialogs::Dialog::Template(Saving {
            install: true,
            category: shelf.keys().next().cloned().unwrap_or_default(),
            fresh: None,
            name: name.to_string_lossy().into_owned(),
            media: false,
            shelf,
            error: String::new(),
        }));
    }
    /// Write in the background, from the session as it is now. Returns false
    /// when the user chose no place.
    pub(super) fn write_template(&mut self, saving: &Saving) -> Result<bool> {
        if self.collection.is_some() {
            return Err("wait until the running export is complete".into());
        }
        self.commit_pending_mix();
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let mut doc = match saving.media {
            true => doc.clone(),
            false => emptied(doc),
        };
        let (to, fresh) = if saving.install {
            saving.place(self.rack.shelf.root())?
        } else {
            let dialog = FileDialog::new().set_title("Save As Template");
            let Some(to) = dialog.set_file_name(saving.name.trim()).save_file() else {
                return Ok(false);
            };
            (to, false)
        };
        let (from, pool) = (self.path.clone(), self.pool.clone());
        let capture = self.hosts.capture(&doc);
        let job = move || {
            capture.note(&mut doc, "Template");
            let made = save(&doc, &from, &to, Some(&pool));
            if made.is_err()
                && fresh
                && let Some(category) = to.parent()
            {
                // Goes only while nothing is in it.
                let _ = std::fs::remove_dir(category);
            }
            made.map_err(|e| e.to_string())
        };
        let worker = thread::Builder::new().name("template".into());
        self.collection = Some(worker.spawn(job)?);
        self.status = "Saving the template".into();
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wav(path: &Path) -> Result<()> {
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 48_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut wav = hound::WavWriter::create(path, spec)?;
        for n in 0..4800 {
            wav.write_sample(n as i16)?;
        }
        Ok(wav.finalize()?)
    }
    fn saving(name: &str, media: bool) -> Saving {
        Saving {
            install: true,
            category: FIRST.into(),
            fresh: None,
            name: name.into(),
            media,
            shelf: Shelf::new(),
            error: String::new(),
        }
    }
    fn finish(studio: &mut Studio) -> Result<PathBuf> {
        let job = studio.collection.take().ok_or("nothing is being saved")?;
        Ok(job.join().map_err(|_| "the worker failed")??)
    }

    #[test]
    fn a_template_begins_sessions_with_or_without_the_media() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("Voice.wav");
        wav(&file)?;
        let path = dir.path().join("Song.brotools");
        let mut doc = Session::stems(&path, &[file])?;
        doc.tracks[0].gain = 0.5;
        let mut keys = brotools_engine::Track::auxiliary("Keys".into());
        keys.routing.auxiliary = false;
        let mut midi = brotools_engine::midi::MidiTrack::empty(480, "Keys");
        let mut events = midi.events.to_vec();
        for (n, status) in [(1, 0x90), (2, 0x80)] {
            let note = brotools_engine::midi::Event {
                tick: 0,
                status,
                meta: None,
                data: vec![60, 64],
                was: None,
            };
            events.insert(n, note);
        }
        midi.events = Arc::new(events);
        keys.midi = Some(midi);
        doc.tracks.push(keys);
        doc.loose = doc.tracks[0].clips.clone();
        doc.save_new(&path)?;
        let mut studio = Studio::default();
        let root = dir.path().join("Settings");
        studio.run(Action::Open(path.clone()))?;
        // Nowhere to put it yet.
        assert!(studio.write_template(&saving("Full", true)).is_err());
        studio.rack.shelf.set_root(root.clone()).ok();
        track_presets::check_bundle(&mut studio, &root)?;
        for (name, media) in [("Full", true), ("Empty", false)] {
            assert!(studio.write_template(&saving(name, media))?);
            // One at a time.
            assert!(studio.write_template(&saving("Other", media)).is_err());
            finish(&mut studio)?;
        }
        assert!(studio.write_template(&saving("Full", true)).is_err());
        assert!(studio.write_template(&saving("a/b", true)).is_err());
        let usual = home(&dir.path().join("Plug-In Settings"));
        assert_eq!(usual, dir.path().join(FOLDER));
        // The folder of this name would fit, its file does not.
        let long = Saving {
            fresh: Some("Drums".into()),
            ..saving(&"x".repeat(250), true)
        };
        assert!(studio.write_template(&long)?);
        assert!(finish(&mut studio).is_err());
        assert_eq!(shelf(&root).keys().collect::<Vec<_>>(), [FIRST]);
        // The open session is still the one it was.
        assert_eq!((&studio.path, studio.dirty()), (&path, false));

        let found = shelf(&root);
        let names: Vec<_> = found[FIRST].iter().map(|t| t.0.as_str()).collect();
        assert_eq!(names, ["Empty", "Full"]);
        let mut sessions = vec![];
        for (name, template) in &found[FIRST] {
            let before = std::fs::read(template)?;
            let path = begin(template, &dir.path().join(name), "Friday")?;
            assert_eq!(path, dir.path().join(name).join("Friday.brotools"));
            assert!(begin(template, &dir.path().join(name), "Friday").is_err());
            let long = "x".repeat(250);
            assert!(begin(template, &dir.path().join(&long), &long).is_err());
            assert!(!dir.path().join(&long).exists());
            studio.run(Action::Open(path.clone()))?;
            assert_eq!(std::fs::read(template)?, before);
            sessions.push(Session::load(&path)?);
        }
        let [empty, full] = &sessions[..] else {
            panic!("two sessions");
        };
        for made in [empty, full] {
            assert_eq!(made.tracks[0].gain, 0.5);
            assert_eq!(made.tracks[1].name, "Keys");
        }
        let notes = |d: &Session| {
            let events = &d.tracks[1].midi.as_ref().unwrap().events;
            events.iter().filter(|e| e.status != 0xff).count()
        };
        assert_eq!((empty.tracks[0].clips.len(), notes(empty)), (0, 0));
        assert_eq!((full.tracks[0].clips.len(), notes(full)), (1, 2));
        assert_eq!((empty.loose.len(), full.loose.len()), (0, 1));
        // The recording was copied, so the session owns it.
        let audio = dir.path().join("Full").join(&full.tracks[0].clips[0].media);
        assert!(audio.is_file() && full.tracks[0].clips[0].media.is_relative());
        Ok(())
    }
}
