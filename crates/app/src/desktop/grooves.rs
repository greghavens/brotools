//! Groove templates: the Groove Clipboard, and files in the folder of the user.
use super::*;
use brotools_engine::Groove;
use std::{fs, io::Read, io::Write as _};

const ENDING: &str = "brogroove";
/// Nothing this large is one of our files.
const LARGEST: u64 = 1 << 23;
pub(super) const CLIPBOARD: &str = "Groove Clipboard";

/// One that was chosen in a window.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Chosen {
    pub name: String,
    /// Its file, unless it is that of the clipboard.
    pub path: Option<PathBuf>,
    pub groove: Arc<Groove>,
}
/// Another template is on the clipboard, or none.
pub(super) fn replaced(chosen: &mut Option<Chosen>) {
    chosen.take_if(|c| c.path.is_none());
}
/// What there is to choose from, for the menus of all windows.
struct Offer {
    when: Instant,
    clipboard: Option<Arc<Groove>>,
    files: Vec<PathBuf>,
    root: PathBuf,
}
fn offer_id() -> egui::Id {
    egui::Id::new("groove templates")
}
fn name_of(path: &Path) -> String {
    let name = path.file_stem().unwrap_or_default();
    name.to_string_lossy().into()
}
const DEPTH: usize = 8;
pub(super) fn list(folder: &Path) -> Vec<PathBuf> {
    let mut left = 4000;
    let mut files = Vec::new();
    let mut pending = vec![(folder.to_owned(), 0)];
    while let Some((dir, depth)) = pending.pop() {
        if left == 0 {
            break;
        }
        let Ok(entries) = fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.take(left) {
            left -= 1;
            let Ok(entry) = entry else { continue };
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() && depth < DEPTH {
                pending.push((entry.path(), depth + 1));
            } else if kind.is_file() && entry.path().extension().is_some_and(|e| e == ENDING) {
                files.push(entry.path());
            }
        }
    }
    files.sort_by_cached_key(|p| p.to_string_lossy().to_lowercase());
    files
}
pub(super) fn read(path: &Path) -> Result<Groove> {
    let name = name_of(path);
    let told = |e: &dyn std::fmt::Display| format!("the groove template “{name}”: {e}");
    let mut bytes = Vec::new();
    let file = fs::File::open(path).map_err(|e| told(&e))?;
    let read = file.take(LARGEST + 1).read_to_end(&mut bytes);
    read.map_err(|e| told(&e))?;
    let groove = serde_json::from_slice::<Groove>(&bytes);
    let groove = groove.map_err(|_| told(&"it is damaged"))?;
    groove.check().map_err(|e| told(&e))?;
    Ok(groove)
}
fn write(folder: &Path, name: &str, groove: &Groove) -> Result<PathBuf> {
    groove.check()?;
    let relative = format!("{}.{ENDING}", name.trim());
    let mut parts = name.trim().split('/').collect::<Vec<_>>();
    let name = parts.pop().unwrap_or_default();
    if !presets::usable(name) || parts.iter().any(|s| !presets::usable(s)) || parts.len() > DEPTH {
        return Err("Use a file name with up to eight folders separated by /".into());
    }
    if !folder.is_absolute() {
        return Err("no folder for groove templates".into());
    }
    fs::create_dir_all(folder)?;
    let saved = folder.join(relative);
    let root = folder.canonicalize()?;
    let mut folder = root.clone();
    for part in parts {
        folder.push(part);
        match fs::create_dir(&folder) {
            Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => return Err(e.into()),
            _ => {}
        }
        if !folder.symlink_metadata()?.is_dir() || !folder.canonicalize()?.starts_with(&root) {
            return Err("Choose a folder inside Grooves".into());
        }
    }
    let mut temp = tempfile::NamedTempFile::new_in(&folder)?;
    serde_json::to_writer(temp.as_file_mut(), groove)?;
    temp.as_file_mut().flush()?;
    temp.as_file().sync_all()?;
    let path = folder.join(format!("{name}.{ENDING}"));
    match temp.persist_noclobber(path) {
        Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => {
            Err("a groove template with this name exists already".into())
        }
        Err(e) => Err(e.error.into()),
        Ok(_) => Ok(saved),
    }
}
impl Chosen {
    pub fn save_copy(
        &self,
        ctx: &egui::Context,
        name: &str,
        comment: &str,
        options: brotools_engine::GrooveOptions,
    ) -> Result<Self> {
        let offer = ctx
            .data(|d| d.get_temp::<Arc<Offer>>(offer_id()))
            .ok_or("No groove folder")?;
        let mut groove = (*self.groove).clone();
        groove.options = Some(options);
        groove.comment = comment.to_owned();
        let path = write(&offer.root, name, &groove)?;
        let name = path
            .strip_prefix(&offer.root)?
            .to_string_lossy()
            .into_owned();
        ctx.data_mut(|d| d.remove::<Arc<Offer>>(offer_id()));
        Ok(Self {
            name,
            path: Some(path),
            groove: Arc::new(groove),
        })
    }
}
/// The entries of a menu. Tells why one could not be taken.
pub(super) fn menu(ui: &mut egui::Ui, chosen: &mut Option<Chosen>) -> Option<String> {
    let offer = ui.data(|d| d.get_temp::<Arc<Offer>>(offer_id()))?;
    let on = |path: Option<&PathBuf>| chosen.as_ref().is_some_and(|c| c.path.as_ref() == path);
    let mut new = None;
    if let Some(groove) = &offer.clipboard
        && ui.selectable_label(on(None), CLIPBOARD).clicked()
    {
        new = Some(Ok(Chosen {
            name: CLIPBOARD.into(),
            path: None,
            groove: groove.clone(),
        }));
    }
    for path in &offer.files {
        // With its ending, so that no two read the same.
        let name = path.strip_prefix(&offer.root).unwrap_or(path);
        let name = name.to_string_lossy().into_owned();
        if ui.selectable_label(on(Some(path)), &name).clicked() {
            let groove = read(path).map(Arc::new);
            new = Some(groove.map(|groove| Chosen {
                name,
                path: Some(path.clone()),
                groove,
            }));
        }
    }
    if offer.clipboard.is_none() && offer.files.is_empty() {
        ui.weak("No groove templates");
    }
    match new? {
        Ok(new) => {
            *chosen = Some(new);
            None
        }
        Err(e) => Some(e.to_string()),
    }
}
/// The question what is to become of a new template.
#[derive(Default)]
pub(super) struct Extract {
    pub comment: String,
    pub name: String,
    pub error: String,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Keep {
    Clipboard,
    Disk,
    Cancel,
}
impl Extract {
    pub fn show(&mut self, ctx: &egui::Context) -> Option<Keep> {
        let mut answer = None;
        egui::Modal::new("extract groove template".into()).show(ctx, |ui| {
            ui.set_width(320.);
            ui.strong("Extract Groove Template");
            ui.label("Comments:");
            let comment = egui::TextEdit::multiline(&mut self.comment);
            let comment = comment.char_limit(brotools_engine::GROOVE_COMMENT);
            ui.add(comment.desired_rows(3).desired_width(310.));
            ui.horizontal(|ui| {
                let label = ui.label("Name on disk:");
                ui.add(egui::TextEdit::singleline(&mut self.name).hint_text("Folder/Name"))
                    .labelled_by(label.id);
            });
            if !self.error.is_empty() {
                ui.colored_label(skin::RED, &self.error);
            }
            ui.horizontal(|ui| {
                for (name, keep) in [
                    ("Save To Groove Clipboard", Keep::Clipboard),
                    ("Save To Disk", Keep::Disk),
                    ("Cancel", Keep::Cancel),
                ] {
                    if ui.button(name).clicked() {
                        answer = Some(keep);
                    }
                }
            });
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                answer = Some(Keep::Cancel);
            }
        });
        answer
    }
}
impl Studio {
    /// Looks for templates now and then, for the menus.
    pub(super) fn offer_grooves(&self, ctx: &egui::Context) {
        let old = ctx.data(|d| d.get_temp::<Arc<Offer>>(offer_id()));
        let clipboard = &self.editing.groove;
        let fresh = old.is_some_and(|o| {
            o.when.elapsed() < Duration::from_secs(1) && o.clipboard == *clipboard
        });
        if !fresh {
            let offer = Offer {
                when: Instant::now(),
                clipboard: clipboard.clone(),
                files: list(&self.rack.shelf.grooves),
                root: self.rack.shelf.grooves.clone(),
            };
            ctx.data_mut(|d| d.insert_temp(offer_id(), Arc::new(offer)));
        }
    }
    /// What was chosen from the clipboard before is no longer chosen.
    pub(super) fn groove_clipboard(&mut self, new: Option<Arc<Groove>>) {
        self.editing.groove = new;
        replaced(&mut self.editing.midi_ops.settings.groove);
        if let Some(d) = &mut self.editing.detective {
            replaced(&mut d.groove);
        }
    }
    pub(super) fn keep_groove(&mut self, groove: Groove, name: Option<&str>) -> Result<()> {
        match name {
            Some(name) => {
                write(&self.rack.shelf.grooves, name, &groove)?;
            }
            None => self.groove_clipboard(Some(Arc::new(groove))),
        }
        let place = name.map_or_else(|| CLIPBOARD.to_owned(), |n| n.trim().to_owned());
        self.status = format!("Groove template saved · {place}");
        Ok(())
    }
}
