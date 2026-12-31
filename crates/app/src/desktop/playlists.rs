//! The Playlist selector of a track, its two dialogs and its keys.
use super::*;
use brotools_engine::Track;
use egui::{Key, Modifiers, TextEdit};
use std::collections::BTreeSet;

/// What the selector or a key asks for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Act {
    /// Ask for the name of a new playlist on the first chosen track, which is empty
    /// or a copy.
    Name { copy: bool },
    /// New playlists on the chosen tracks, or on every track.
    Fresh { copy: bool, every: bool },
    /// Show the playlist in this lane.
    Show(usize),
    /// Show the next one, or the one before.
    Step(bool),
    /// Ask which ones to delete.
    Unused,
}
/// The name of a new playlist as it is typed.
pub(super) struct Naming {
    /// The mark of its track.
    track: Option<u64>,
    copy: bool,
    name: String,
    fresh: bool,
}
impl Naming {
    /// Return went to the dialog and left the field.
    pub fn again(&mut self) {
        self.fresh = true;
    }
    pub fn show(&mut self, ui: &mut egui::Ui, ok: &mut bool, done: &mut bool) {
        ui.set_width(300.);
        ui.heading(match self.copy {
            true => "Duplicate Playlist",
            false => "New Playlist",
        });
        ui.label("Name the playlist:");
        let edit = TextEdit::singleline(&mut self.name).id_salt("playlist name");
        let edit = ui.add(edit.desired_width(f32::INFINITY));
        if std::mem::take(&mut self.fresh) {
            edit.request_focus();
        }
        dialogs::buttons(ui, "OK", ok, done);
    }
}
/// The playlists of a track that can be deleted, and those that will be.
pub(super) struct Unused {
    track: Option<u64>,
    rows: Vec<(Option<u64>, String)>,
    picked: BTreeSet<usize>,
    /// Where a range starts.
    from: usize,
}
impl Unused {
    fn click(&mut self, n: usize, held: Modifiers) {
        if held.shift {
            self.picked.extend(self.from.min(n)..=self.from.max(n));
            return;
        }
        if !held.command {
            self.picked.clear();
        }
        if !self.picked.remove(&n) {
            self.picked.insert(n);
        }
        self.from = n;
    }
    pub fn show(&mut self, ui: &mut egui::Ui, ok: &mut bool, done: &mut bool) {
        ui.set_width(300.);
        ui.heading("Delete Unused Playlists");
        ui.label("Select the playlists to delete:");
        let mut click = None;
        let rows = self.rows.iter().enumerate();
        egui::ScrollArea::vertical()
            .max_height(200.)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for (n, (_, name)) in rows {
                    if ui
                        .selectable_label(self.picked.contains(&n), name)
                        .clicked()
                    {
                        click = Some(n);
                    }
                }
            });
        if let Some(n) = click {
            self.click(n, ui.input(|i| i.modifiers));
        }
        ui.label("This cannot be undone, and clears the undo history. No audio file is deleted.");
        dialogs::buttons(ui, "Delete", ok, done);
        *ok &= !self.picked.is_empty();
    }
}
/// The menu of the selector.
pub(super) fn menu(ui: &mut egui::Ui, doc: &Session, track: usize) -> Option<board::Do> {
    let lanes = doc.playlists(track);
    let mut what = None;
    for lane in &lanes {
        if ui
            .selectable_label(lane.lane == track, &lane.name)
            .clicked()
        {
            what = Some(Act::Show(lane.lane));
        }
    }
    if lanes.is_empty() {
        return None;
    }
    ui.separator();
    for (name, act) in [
        ("New…", Act::Name { copy: false }),
        ("Duplicate…", Act::Name { copy: true }),
    ] {
        if ui.button(name).clicked() {
            what = Some(act);
        }
    }
    let mut what = what.map(board::Do::Playlist);
    if ui.button("Rename…").clicked() {
        what = Some(board::Do::Rename);
    }
    let unused = egui::Button::new("Delete Unused…");
    if ui
        .add_enabled(lanes.iter().any(|l| l.aside), unused)
        .clicked()
    {
        what = Some(board::Do::Playlist(Act::Unused));
    }
    if what.is_some() {
        ui.close();
    }
    what
}
/// The keys of the official list. Those with Start exist where it is reported.
pub(super) fn keys() -> Vec<(Modifiers, Key, board::Do)> {
    let (all, alt, shift) = (Modifiers::COMMAND, Modifiers::ALT, Modifiers::SHIFT);
    let mut keys = vec![
        (shift, Key::ArrowDown, Act::Step(true)),
        (shift, Key::ArrowUp, Act::Step(false)),
    ];
    if let Some(start) = edit_menus::START {
        for copy in [false, true] {
            let held = if copy { start | all } else { start };
            let fresh = |every| Act::Fresh { copy, every };
            keys.extend([
                (held, Key::Backslash, Act::Name { copy }),
                (held | alt, Key::Backslash, fresh(true)),
                (held | alt | shift, Key::Backslash, fresh(false)),
            ]);
        }
    }
    let keys = keys.into_iter();
    keys.map(|(held, key, act)| (held, key, board::Do::Playlist(act)))
        .collect()
}

impl Studio {
    /// The first side of a track that has playlists.
    fn playlist_track(&self) -> Result<usize> {
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let mut chosen = self.chosen().into_iter();
        let own = chosen.find(|&i| !doc.playlists(i).is_empty());
        Ok(own.ok_or("select an audio track first")?)
    }
    pub(super) fn playlist_act(&mut self, act: Act) -> Result<()> {
        if self.tape.live.is_some() {
            return Err(live::BUSY.into());
        }
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let mark = |t: &Track| t.props.mark.id();
        match act {
            Act::Name { copy } => {
                let own = self.playlist_track()?;
                self.board.dialog = Some(board::Dialog::Playlist(Naming {
                    track: mark(&doc.tracks[own]),
                    copy,
                    name: doc.playlist_name(own)?,
                    fresh: true,
                }));
                Ok(())
            }
            Act::Unused => {
                let own = self.playlist_track()?;
                let lanes = doc.playlists(own).into_iter().filter(|l| l.aside);
                let rows = lanes.map(|l| (mark(&doc.tracks[l.lane]), l.name));
                let rows = rows.collect::<Vec<_>>();
                if rows.is_empty() {
                    return Err("this track has no unused playlists".into());
                }
                self.board.dialog = Some(board::Dialog::Unused(Unused {
                    track: mark(&doc.tracks[own]),
                    rows,
                    picked: BTreeSet::new(),
                    from: 0,
                }));
                Ok(())
            }
            Act::Fresh { copy, every } => {
                let mut tracks = match every {
                    true => (0..doc.tracks.len()).collect(),
                    false => self.chosen(),
                };
                tracks.retain(|&i| !doc.playlists(i).is_empty() && doc.is_shown(i));
                self.new_playlists(&tracks, None, copy)
            }
            Act::Show(lane) => {
                let own = self.playlist_track()?;
                self.playlists("Changed the playlist", |d| d.choose_playlist(own, lane))
            }
            Act::Step(later) => {
                let tracks = self.chosen();
                self.playlists("Changed the playlist", |d| d.step_playlists(&tracks, later))
            }
        }
    }
    fn new_playlists(
        &mut self,
        tracks: &BTreeSet<usize>,
        name: Option<&str>,
        copy: bool,
    ) -> Result<()> {
        let done = match copy {
            true => "Duplicated the playlist",
            false => "New playlist",
        };
        self.playlists(done, |d| d.new_playlists(tracks, name, copy))
    }
    fn marked(&self, mark: Option<u64>) -> Result<usize> {
        let mut all = self.doc.iter().flat_map(|d| &d.tracks);
        let own = all.position(|t| mark.is_some() && t.props.mark.id() == mark);
        Ok(own.ok_or("this track is gone")?)
    }
    pub(super) fn put_playlist(&mut self, naming: &Naming) -> Result<()> {
        let own = self.marked(naming.track)?;
        self.new_playlists(&BTreeSet::from([own]), Some(&naming.name), naming.copy)
    }
    /// The one edit of playlists that is no step to undo.
    pub(super) fn delete_unused(&mut self, unused: &Unused) -> Result<()> {
        self.marked(unused.track)?;
        let rows = unused.picked.iter().filter_map(|&n| unused.rows.get(n));
        // One can be showing by now, which the session refuses.
        let lanes = rows.map(|(mark, _)| self.marked(*mark));
        let lanes = lanes.collect::<Result<BTreeSet<_>>>()?;
        self.playlists("Deleted unused playlists", |d| d.delete_playlists(&lanes))?;
        // An older state would still have them.
        self.history.clear();
        Ok(())
    }
    /// Playback goes on, and what is selected stays so as time on the same tracks.
    fn playlists(
        &mut self,
        done: &str,
        edit: impl FnOnce(&mut Session) -> Result<()>,
    ) -> Result<()> {
        self.commit_pending_mix();
        let before = self.doc.clone().ok_or("open a session")?;
        let mut next = before.clone();
        edit(&mut next)?;
        if next == before {
            self.status = "Nothing to change".into();
            return Ok(());
        }
        let selected = self.ranged() || self.selection.is_some();
        let range = self.area().ok().filter(|_| selected);
        let range = range.map(|a| a.span().range());
        let target = self.paste_target.or(self.selection.map(|s| s.0));
        let places = next.places_since(&before);
        let place = |i: usize| match &places {
            Some(all) => all.get(i).copied().flatten(),
            None => Some(i),
        };
        let chosen = self.chosen().into_iter().filter_map(place);
        let (chosen, target) = (chosen.collect::<BTreeSet<_>>(), target.and_then(place));
        self.editing.carry = true;
        let taken = self.refresh(next, self.path.clone(), self.pool.clone());
        self.editing.carry = false;
        taken?;
        self.history.record(before);
        let ends = chosen.first().copied().zip(chosen.last().copied());
        self.choose(chosen);
        self.paste_target = target.or(self.paste_target);
        if let Some(((first, last), range)) = ends.zip(range) {
            self.span = Some(tools::Span::over(first..=last, &range));
        }
        self.status = done.into();
        Ok(())
    }
}

#[cfg(test)]
#[path = "playlists_tests.rs"]
mod tests;
