//! Named track bundles. Use the session import preview to show routing and media changes.
use super::*;
use std::thread;
use std::{collections::BTreeSet, fs, ops::Range, path::Path, sync::Arc};

#[derive(Default)]
pub(super) struct Presets {
    category: String,
    name: String,
    tags: String,
    query: String,
    members: bool,
    audio: bool,
    midi: bool,
    range: bool,
    items: Vec<(String, PathBuf)>,
    error: String,
}
fn home(root: &Path) -> Result<PathBuf> {
    if root.as_os_str().is_empty() {
        return Err("Choose a settings folder first".into());
    }
    let base = root
        .parent()
        .filter(|_| root.ends_with("Plug-In Settings"))
        .unwrap_or(root);
    Ok(base.join("Track Presets"))
}
fn catalog(root: &Path) -> Result<Vec<(String, PathBuf)>> {
    let shelf = home(root)?;
    let mut out = Vec::new();
    if !shelf.try_exists()? {
        return Ok(out);
    }
    for category in fs::read_dir(shelf)? {
        let category = category?;
        if !category.file_type()?.is_dir() {
            continue;
        }
        for item in fs::read_dir(category.path())? {
            let item = item?;
            if !item.file_type()?.is_dir() || item.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            let path = item.path().join("Tracks.brotools");
            if !path.is_file() {
                continue;
            }
            let tags = fs::read_to_string(item.path().join("Tags.txt")).unwrap_or_default();
            let label = format!(
                "{} / {}   {}",
                category.file_name().to_string_lossy(),
                item.file_name().to_string_lossy(),
                tags
            );
            out.push((label, path));
        }
    }
    out.sort();
    Ok(out)
}
impl Presets {
    pub(super) fn extract(
        &self,
        mut doc: Session,
        mut selected: BTreeSet<usize>,
        range: Option<Range<u64>>,
    ) -> Result<Session> {
        if selected.is_empty() {
            return Err("Select tracks first".into());
        }
        if self.members {
            for i in selected.clone() {
                selected.extend(doc.members(i));
            }
        }
        // The deletion API treats both stereo sides and all takes as a unit.
        // Keep complete strips until deletion, then remove their inactive playlists.
        for row in doc.session_rows() {
            if row.tracks.iter().any(|i| selected.contains(i)) {
                selected.extend(row.tracks);
                selected.extend(row.lanes);
            }
        }
        let gone = (0..doc.tracks.len())
            .filter(|i| !selected.contains(i))
            .collect::<BTreeSet<_>>();
        if !gone.is_empty() {
            doc.delete_tracks(&gone, false)?;
        }
        if doc.tracks.iter().any(|t| t.props.aside) {
            doc = doc.without_playlists()?.0.into_owned();
        }
        if doc.tracks.is_empty() {
            return Err("No tracks to save".into());
        }
        doc.loose.clear();
        doc.locations.clear();
        doc.video = None;
        doc.grouping.project_notes = Arc::default();
        doc.minimum_frames = None;
        let mut shown = Vec::new();
        for (i, t) in doc.tracks.iter_mut().enumerate() {
            if t.frozen.is_some() {
                return Err("Unfreeze tracks before making a preset".into());
            }
            if let Some(keys) = &mut t.midi {
                if !self.midi {
                    t.clips.clear();
                    t.props.notes_end = None;
                    Arc::make_mut(&mut keys.events).retain(|e| e.status == 0xff);
                } else if self.range {
                    shown.push((i, t.props.note_clips));
                    t.props.note_clips = true;
                }
            } else if !self.audio {
                t.clips.clear();
            }
        }
        if self.range {
            let r = range
                .filter(|r| !r.is_empty())
                .ok_or("Select an edit range first")?;
            doc.settle_note_clips(None)?;
            let before = doc.clone();
            let all = (0..doc.tracks.len()).collect();
            let end = doc.end()?;
            if end > r.end {
                doc.clear_range(&all, r.end..end, false)?;
            }
            if r.start > 0 {
                doc.clear_range(&all, 0..r.start, false)?;
            }
            doc.settle_note_clips(Some(&before))?;
            for (i, was) in shown {
                doc.tracks[i].props.note_clips = was;
            }
        }
        doc.loose.clear();
        Ok(doc)
    }
    fn destination(&self, root: &Path) -> Result<PathBuf> {
        let category = templates::file_name(&self.category)?;
        let name = templates::file_name(&self.name)?;
        let to = home(root)?.join(category).join(name);
        if to.try_exists()? {
            return Err("A preset with this name already exists".into());
        }
        Ok(to)
    }
}
fn publish(
    doc: &Session,
    project: &Path,
    pool: &MediaPool,
    to: &Path,
    tags: &str,
) -> Result<PathBuf> {
    let parent = to.parent().ok_or("missing preset category")?;
    fs::create_dir_all(parent)?;
    let stage = tempfile::tempdir_in(parent)?;
    let bundle = stage.path().join("Bundle");
    doc.collect_as(project, &bundle, "Tracks.brotools", None, Some(pool))?;
    fs::write(bundle.join("Tags.txt"), tags)?;
    brotools_engine::publish_folder(&bundle, to)?;
    Ok(to.join("Tracks.brotools"))
}
#[cfg(test)]
pub(super) fn check_bundle(studio: &mut Studio, root: &Path) -> Result<()> {
    let original = studio.doc.clone().unwrap();
    let w = Presets {
        category: "Band".into(),
        name: "Verse".into(),
        tags: "live strings".into(),
        audio: true,
        range: true,
        ..Default::default()
    };
    let mut grouped = original.clone();
    let folder = grouped.add_folder("Band", 0, false)?;
    let id = grouped.tracks[folder].props.folder.unwrap().id;
    grouped.tracks[1].props.within = Some(id);
    let mut folders = Presets::default();
    let alone = folders.extract(grouped.clone(), [folder].into(), None)?;
    assert_eq!(alone.tracks.len(), 1);
    folders.members = true;
    let together = folders.extract(grouped, [folder].into(), None)?;
    assert_eq!(together.tracks.len(), 2);
    assert_eq!(together.members(0), [1].into());
    let mut performance = original.clone();
    let midi = performance.tracks[1].midi.as_mut().unwrap();
    let events = Arc::make_mut(&mut midi.events);
    let on = events[1].clone();
    let off = events[2].clone();
    events.truncate(1);
    for tick in [0, 480, 960] {
        events.push(brotools_engine::midi::Event { tick, ..on.clone() });
        events.push(brotools_engine::midi::Event {
            tick: tick + 120,
            ..off.clone()
        });
    }
    events.push(brotools_engine::midi::Event {
        tick: 1440,
        status: 0xff,
        meta: Some(0x2f),
        data: vec![],
        was: None,
    });
    let clock = brotools_engine::midi::Score::compile(&performance)?;
    let selection = clock.frame_at_tick(480)?..clock.frame_at_tick(960)?;
    let part = Presets {
        midi: true,
        range: true,
        ..Default::default()
    }
    .extract(performance, [1].into(), Some(selection.clone()))?;
    let score = brotools_engine::midi::Score::compile(&part)?;
    assert_eq!(score.notes[0].len(), 1);
    assert_eq!(score.notes[0][0].start, selection.start);
    let path = w.destination(root)?;
    let cut = w.extract(original.clone(), [0].into(), Some(240..480))?;
    assert_eq!(cut.tracks.len(), 1);
    let clip = &cut.tracks[0].clips[0];
    assert_eq!((clip.start, clip.frames, clip.offset), (240, 240, 240));
    assert!(cut.loose.is_empty());
    let saved = publish(&cut, &studio.path, &studio.pool, &path, &w.tags)?;
    assert!(w.destination(root).is_err());
    let found = catalog(root)?;
    assert_eq!(found.len(), 1);
    assert!(found[0].0.contains("Band / Verse") && found[0].0.contains("live strings"));
    let read = Session::load(&saved)?;
    assert_eq!(read.tracks[0].clips[0].frames, 240);
    studio.recall_tracks(saved)?;
    assert!(studio.session_data.is_some());
    studio.session_data = None;
    let bare = Presets::default().extract(original.clone(), [0, 1].into(), None)?;
    assert!(bare.tracks[0].clips.is_empty());
    assert!(
        bare.tracks[1]
            .midi
            .as_ref()
            .unwrap()
            .events
            .iter()
            .all(|e| e.meta.is_some())
    );
    let with = Presets {
        midi: true,
        ..Default::default()
    }
    .extract(original.clone(), [1].into(), None)?;
    assert_eq!(with.tracks[0].midi, original.tracks[1].midi);
    assert_eq!(studio.doc.as_ref(), Some(&original));
    Ok(())
}
impl Studio {
    pub(super) fn open_track_presets(&mut self) {
        let mut state = Presets {
            category: "My Tracks".into(),
            ..Default::default()
        };
        match catalog(self.rack.shelf.root()) {
            Ok(v) => state.items = v,
            Err(e) => state.error = e.to_string(),
        }
        self.track_presets = Some(state);
    }
    fn save_tracks(&mut self, w: &Presets) -> Result<()> {
        if self.collection.is_some() || self.taken() {
            return Err("Finish the current operation first".into());
        }
        let to = w.destination(self.rack.shelf.root())?;
        let mut doc = self.doc.clone().ok_or("Open a session")?;
        let selected = self.chosen();
        let range = self.time_range();
        let capture = self.hosts.capture(&doc);
        let from = self.path.clone();
        let pool = self.pool.clone();
        let options = Presets {
            audio: w.audio,
            midi: w.midi,
            members: w.members,
            range: w.range,
            ..Default::default()
        };
        let tags = w.tags.clone();
        let job = move || {
            capture.note(&mut doc, "Track Preset");
            options
                .extract(doc, selected, range)
                .and_then(|tracks| publish(&tracks, &from, &pool, &to, &tags))
                .map_err(|e| e.to_string())
        };
        self.collection = Some(
            thread::Builder::new()
                .name("track preset".into())
                .spawn(job)?,
        );
        self.status = "Saving track preset".into();
        Ok(())
    }
    pub(super) fn track_presets_window(&mut self, ctx: &egui::Context) {
        let Some(mut w) = self.track_presets.take() else {
            return;
        };
        let mut open = true;
        let mut save = false;
        let mut recall = None;
        egui::Window::new("Track Presets")
            .open(&mut open)
            .show(ctx, |ui| {
                ui.heading("Recall tracks");
                ui.add(egui::TextEdit::singleline(&mut w.query).hint_text("Category, name or tag"));
                let search = w.query.to_lowercase();
                egui::ScrollArea::vertical()
                    .max_height(175.)
                    .show(ui, |ui| {
                        for (label, path) in &w.items {
                            if label.to_lowercase().contains(&search)
                                && ui.selectable_label(false, label).clicked()
                            {
                                recall = Some(path.clone());
                            }
                        }
                        if w.items.is_empty() {
                            ui.label("No saved track presets.");
                        }
                    });
                ui.separator();
                ui.heading("Save selected tracks");
                for (label, value) in [
                    ("Category", &mut w.category),
                    ("Name", &mut w.name),
                    ("Tags", &mut w.tags),
                ] {
                    ui.horizontal(|ui| {
                        ui.label(label);
                        ui.text_edit_singleline(value);
                    });
                }
                ui.checkbox(&mut w.members, "Include folder members");
                ui.checkbox(&mut w.audio, "Include audio clips");
                ui.checkbox(&mut w.midi, "Include MIDI clips");
                ui.checkbox(&mut w.range, "Limit clips to edit selection");
                ui.label("Audio clips copy their complete source files.");
                save = ui
                    .add_enabled(
                        !self.chosen().is_empty(),
                        egui::Button::new("Save Track Preset"),
                    )
                    .clicked();
                if !w.error.is_empty() {
                    ui.colored_label(C::LIGHT_RED, &w.error);
                }
            });
        let done = if save {
            self.save_tracks(&w)
        } else if let Some(path) = recall {
            self.recall_tracks(path)
        } else {
            if open {
                self.track_presets = Some(w);
            }
            return;
        };
        if let Err(e) = done {
            w.error = e.to_string();
            self.track_presets = Some(w);
        }
    }
}
