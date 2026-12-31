//! Settings of plug-ins of other makers, kept as files like those of our own. Each
//! holds the state that the plug-in gave, and where its controls stand.
use super::*;
use brotools_engine::plugins::{Foreign, Insert, State, Values};
use plugins::{Change, Question, Rack};
use presets::{ENDING, LARGE, usable};
use serde_json::{Value, json};
use skin::*;
use std::{fs, io::Read, io::Write as _};
use window::plate;

const FACTORY: &str = "<factory default>";
const DEFAULT: &str = "user-default.json";
const HOSTED: &str = "Hosted";

/// What a sound is made of.
type Sound = (Values, Option<State>);
fn sound(own: &Foreign) -> Sound {
    (own.values.clone(), own.state.clone())
}
/// What a window knows about the settings of its plug-in.
#[derive(Clone, Default)]
pub(super) struct Hosted {
    /// The plug-in, and the place it is in.
    of: Option<(usize, usize, String)>,
    /// The file or the default that was taken up last, and what it held.
    name: String,
    path: Option<PathBuf>,
    kept: Option<Sound>,
    /// The edits that Compare has put aside.
    held: Option<Sound>,
}
#[derive(Clone, Debug)]
pub(super) enum Ask {
    Save,
    SaveAs,
    Copy,
    Paste,
    Import,
    SetDefault,
    ClearDefault,
    Compare,
    /// A file, or the settings that the plug-in begins with.
    Take(Option<PathBuf>),
    Step(isize),
}
/// The folder of one plug-in. Its number can hold what no file name takes.
fn folder(root: &Path, own: &Foreign) -> PathBuf {
    let tidy = |c: char| {
        if c.is_ascii_alphanumeric() || "-_.".contains(c) {
            c
        } else {
            '_'
        }
    };
    let id = own.id.chars().map(tidy).take(120).collect::<String>();
    root.join(HOSTED).join(format!("{}-{id}", own.format))
}
fn name_of(path: &Path) -> String {
    path.file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into()
}
fn list(root: &Path, own: &Foreign) -> Vec<PathBuf> {
    let all = fs::read_dir(folder(root, own))
        .into_iter()
        .flatten()
        .flatten();
    let all = all.map(|e| e.path()).take(4_000);
    let mut all = all
        .filter(|p| p.extension().is_some_and(|e| e == ENDING))
        .collect::<Vec<_>>();
    all.sort_by_key(|p| name_of(p).to_lowercase());
    all
}
fn read(path: &Path, own: &Foreign) -> Result<Sound> {
    let name = name_of(path);
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(LARGE + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > LARGE {
        return Err(format!("“{name}” is no settings file").into());
    }
    let damaged = || format!("the settings file “{name}” is damaged");
    let mut file = serde_json::from_slice::<Value>(&bytes).map_err(|_| damaged())?;
    if file["version"] != 1 {
        return Err(match file["version"].is_number() {
            true => format!("“{name}” needs another version of Bro Tools"),
            false => damaged(),
        }
        .into());
    }
    if file["format"] != own.format || file["id"] != own.id {
        let other = file["plugin"].as_str().unwrap_or("another plug-in");
        return Err(format!("the settings in “{name}” are for {other}").into());
    }
    let values = serde_json::from_value::<Values>(file["values"].take());
    let values = values.map_err(|_| damaged())?;
    let state = serde_json::from_value::<Option<State>>(file["state"].take());
    let state = state.map_err(|_| damaged())?;
    if !values.are_sound() {
        return Err(damaged().into());
    }
    Ok((values, state))
}
fn write(path: &Path, own: &Foreign, replace: bool) -> Result<()> {
    let folder = path.parent().ok_or("no folder for settings")?;
    fs::create_dir_all(folder)?;
    // The name of the plug-in is there for people who read it.
    let file = json!({
        "version": 1,
        "format": own.format,
        "id": own.id,
        "plugin": own.name,
        "values": own.values,
        "state": own.state,
    });
    let mut temp = tempfile::NamedTempFile::new_in(folder)?;
    serde_json::to_writer(temp.as_file_mut(), &file)?;
    temp.as_file_mut().flush()?;
    temp.as_file().sync_all()?;
    if replace {
        temp.persist(path)?;
        return Ok(());
    }
    match temp.persist_noclobber(path) {
        Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => {
            Err("settings with this name exist already".into())
        }
        Err(e) => Err(e.error.into()),
        Ok(_) => Ok(()),
    }
}
/// A new one begins with the user default, if there is one.
pub(super) fn begin(root: &Path, insert: &mut Insert) -> Result<()> {
    let Some(own) = insert.foreign.as_mut().filter(|f| f.state.is_none()) else {
        return Ok(());
    };
    let path = folder(root, own).join(DEFAULT);
    if path.is_file() {
        (own.values, own.state) = read(&path, own)?;
    }
    Ok(())
}
/// The controls in the header of its window.
pub(super) fn header(
    ui: &mut egui::Ui,
    all: Rect,
    root: &Path,
    own: &Foreign,
    now: &Hosted,
    copied: bool,
) -> Option<Ask> {
    let at = |top: f32, left: f32, high: f32, wide: f32| {
        Rect::from_min_size(all.min + vec2(left, top), vec2(wide, high))
    };
    let mut ask = None;
    let place = at(3., 240., 12., 12.);
    let press = key(
        ui,
        place,
        Key::new("Settings Menu", "Plug-In Settings menu"),
    );
    icons::mark(ui, place, "dropdown-small", C::WHITE);
    window::choices(&press, |ui| {
        let default = folder(root, own).join(DEFAULT).is_file();
        for (on, name, what) in [
            (true, "Save Settings", Ask::Save),
            (true, "Save Settings As…", Ask::SaveAs),
            (true, "Copy Settings", Ask::Copy),
            (copied, "Paste Settings", Ask::Paste),
            (true, "Import Settings…", Ask::Import),
            (true, "Set As User Default", Ask::SetDefault),
            (
                default,
                "Use Factory Default for New Ones",
                Ask::ClearDefault,
            ),
        ] {
            if ui.add_enabled(on, egui::Button::new(name)).clicked() {
                ask = Some(what);
            }
        }
    });
    let shown = match now.name.as_str() {
        "" => "<session settings>",
        name => name,
    };
    let press = tracks::field(ui, at(20., 140., 17., 112.), "Librarian", shown, true);
    window::choices(&press, |ui| {
        if ui.selectable_label(now.name == FACTORY, FACTORY).clicked() {
            ask = Some(Ask::Take(None));
        }
        for path in list(root, own) {
            let on = now.path.as_ref() == Some(&path);
            if ui.selectable_label(on, name_of(&path)).clicked() {
                ask = Some(Ask::Take(Some(path)));
            }
        }
    });
    for (x, name, word, by) in [
        (140., "Previous Setting", "−", -1),
        (156., "Next Setting", "+", 1),
    ] {
        if plate(ui, at(38., x, 17., 16.), Key::new(name, name), word).clicked() {
            ask = Some(Ask::Step(by));
        }
    }
    let help = "Switch between the saved and the edited settings";
    let face = Key::new("Compare", help).lit(now.held.is_some(), PICKED);
    let face = face.enabled(now.kept.is_some());
    if plate(ui, at(38., 191., 17., 60.), face, "Compare").clicked() {
        ask = Some(Ask::Compare);
    }
    ask
}
impl Hosted {
    /// Another plug-in is here, or it is somewhere else.
    pub fn follow(&mut self, track: usize, slot: usize, own: &Foreign) {
        let of = Some((track, slot, own.id.clone()));
        if self.of != of {
            *self = Self {
                of,
                ..Self::default()
            };
        }
    }
}
impl Studio {
    /// The settings of this plug-in as it has them now, which it is asked for.
    fn hosted_now(&self, track: usize, slot: usize) -> Result<Foreign> {
        let mut doc = self.doc.clone().ok_or("open a session")?;
        self.hosts.capture(&doc).insist(&mut doc, None)?;
        let own = doc.tracks.get(track).and_then(|t| t.inserts.get(slot));
        let own = own.and_then(|i| i.foreign.clone());
        own.ok_or_else(|| "this plug-in is gone".into())
    }
    /// Opens the plug-in anew with these settings, as one step.
    fn take_hosted(&mut self, track: usize, slot: usize, new: Sound) -> Result<()> {
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let own = doc.tracks.get(track).and_then(|t| t.inserts.get(slot));
        let mut own = own.ok_or("this plug-in is gone")?.clone();
        let foreign = own.foreign.as_mut().ok_or("this plug-in is gone")?;
        foreign.instance = 0;
        (foreign.values, foreign.state) = new;
        self.change_chain(track, Change::Hosted(slot, Box::new(own)))?;
        Ok(())
    }
    pub(super) fn answer_hosted(&mut self, rack: &mut Rack, ask: Ask) -> Result<()> {
        let (track, slot) = (rack.track, rack.slot);
        let root = self.rack.shelf.root().to_owned();
        if !root.is_absolute() {
            return Err("no folder for settings".into());
        }
        let now = self.hosted_now(track, slot)?;
        let of = Some((track, slot, now.id.clone()));
        let known = |name: String, path: Option<PathBuf>, kept: Sound| Hosted {
            of: of.clone(),
            name,
            path,
            kept: Some(kept),
            held: None,
        };
        let mut taken = None;
        match ask {
            Ask::Save if rack.hosted.path.is_some() => {
                let path = rack
                    .hosted
                    .path
                    .clone()
                    .ok_or("save it under a name first")?;
                // Somebody may have put another one there since.
                if rack.hosted.kept.as_ref() != Some(&read(&path, &now)?) {
                    return Err("this settings file has changed since it was loaded".into());
                }
                write(&path, &now, true)?;
                self.status = format!("Saved {}", name_of(&path));
                rack.hosted = known(name_of(&path), Some(path), sound(&now));
            }
            Ask::Save | Ask::SaveAs => {
                let Some(Question::Name { typed, .. }) = &rack.question else {
                    rack.question = Some(Question::Name {
                        typed: String::new(),
                        error: String::new(),
                    });
                    return Ok(());
                };
                let name = typed.trim().to_owned();
                if !usable(&name) {
                    return Err("this name cannot be used for a file".into());
                }
                let path = folder(&root, &now).join(format!("{name}.{ENDING}"));
                write(&path, &now, false)?;
                rack.question = None;
                self.status = format!("Saved {name}");
                rack.hosted = known(name, Some(path), sound(&now));
            }
            Ask::Copy => {
                self.status = format!("Copied the settings of {}", now.name);
                self.rack.hosted = Some(now.clone());
            }
            Ask::Paste => {
                let own = self.rack.hosted.as_ref();
                let own = own.filter(|f| (&f.format, &f.id) == (&now.format, &now.id));
                let own = own.ok_or("copy settings of this plug-in first")?;
                let new = sound(own);
                self.take_hosted(track, slot, new)?;
            }
            Ask::Import => {
                let dialog = FileDialog::new().add_filter("Bro Tools settings", &[ENDING]);
                let Some(file) = dialog.set_title("Import Settings").pick_file() else {
                    return Ok(());
                };
                let (values, state) = read(&file, &now)?;
                let path = folder(&root, &now).join(format!("{}.{ENDING}", name_of(&file)));
                let same = path.is_file() && read(&path, &now)? == (values.clone(), state.clone());
                if !same {
                    let own = Foreign {
                        values,
                        state,
                        ..now.clone()
                    };
                    write(&path, &own, false)?;
                }
                taken = Some(Some(path));
            }
            Ask::SetDefault => {
                write(&folder(&root, &now).join(DEFAULT), &now, true)?;
                self.status = format!("Set the user default of {}", now.name);
            }
            Ask::ClearDefault => {
                fs::remove_file(folder(&root, &now).join(DEFAULT))?;
                self.status = format!("New ones of {} begin as it does", now.name);
            }
            Ask::Compare => {
                let kept = rack.hosted.kept.clone().ok_or("load settings first")?;
                let new = match rack.hosted.held.take() {
                    Some(held) => held,
                    None => {
                        rack.hosted.held = Some(sound(&now));
                        kept
                    }
                };
                self.take_hosted(track, slot, new)?;
            }
            Ask::Take(path) => taken = Some(path),
            Ask::Step(by) => {
                // The settings that it begins with come first.
                let all = std::iter::once(None).chain(list(&root, &now).into_iter().map(Some));
                let all = all.collect::<Vec<_>>();
                let old = all.iter().position(|p| *p == rack.hosted.path);
                let old = old.unwrap_or(0) as isize;
                let next = (old + by).rem_euclid(all.len() as isize);
                taken = Some(all[next as usize].clone());
            }
        }
        if let Some(path) = taken {
            let new = match &path {
                Some(path) => read(path, &now)?,
                None => Sound::default(),
            };
            self.take_hosted(track, slot, new.clone())?;
            let name = path.as_deref().map_or_else(|| FACTORY.into(), name_of);
            self.status = format!("Loaded {name}");
            rack.hosted = known(name, path, new);
        }
        Ok(())
    }
}
