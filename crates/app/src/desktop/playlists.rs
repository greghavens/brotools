//! The Playlist selector of a track, its two dialogs and its keys.
use super::*;
use egui::{Key, Modifiers, TextEdit};
use std::collections::BTreeSet;

/// What the selector or a key asks for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Act {
    Instrument,
    /// Ask for the name of a new playlist on the first chosen track, which is empty
    /// or a copy.
    Name {
        copy: bool,
    },
    /// New playlists on the chosen tracks, or on every track.
    Fresh {
        copy: bool,
        every: bool,
    },
    /// Ask for another name of the track, and so of the playlist that shows.
    Rename,
    /// Show the playlist in this lane.
    Show(usize),
    /// Show the next one, or the one before.
    Step(bool),
    /// Ask which ones to delete.
    Unused,
}
/// The track a dialog belongs to, whatever is selected or moved while it is open.
struct Owner {
    mark: Option<u64>,
    title: String,
}
/// The name of a new playlist as it is typed.
pub(super) struct Naming {
    track: Owner,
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
        ui.label(format!("Name the playlist of {}:", self.track.title));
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
    track: Owner,
    /// The mark of each lane, and its name in the list.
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
        ui.label(format!(
            "Select the playlists of {} to delete:",
            self.track.title
        ));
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
    if ui.button("Rename…").clicked() {
        what = Some(Act::Rename);
    }
    let unused = egui::Button::new("Delete Unused…");
    if ui
        .add_enabled(lanes.iter().any(|l| l.aside), unused)
        .clicked()
    {
        what = Some(Act::Unused);
    }
    if what.is_some() {
        ui.close();
    }
    what.map(board::Do::Playlist)
}
/// The keys of the official list, and whether they go on while they are held.
pub(super) fn keys() -> Vec<(Modifiers, Key, board::Do, bool)> {
    let (all, alt, shift) = (Modifiers::COMMAND, Modifiers::ALT, Modifiers::SHIFT);
    let mut keys = vec![
        (shift, Key::ArrowDown, Act::Step(true), true),
        (shift, Key::ArrowUp, Act::Step(false), true),
    ];
    let start = start::START;
    for copy in [false, true] {
        let held = if copy { start | all } else { start };
        let fresh = |every| Act::Fresh { copy, every };
        keys.extend([
            (held, Key::Backslash, Act::Name { copy }, false),
            (held | alt, Key::Backslash, fresh(true), false),
            (held | alt | shift, Key::Backslash, fresh(false), false),
        ]);
    }
    let keys = keys.into_iter();
    keys.map(|(held, key, act, steps)| (held, key, board::Do::Playlist(act), steps))
        .collect()
}

impl Studio {
    /// The commands of the selector on the track `at`, or of the keys, which go to
    /// the first of the chosen tracks that can have playlists.
    pub(super) fn playlist_act(&mut self, act: Act, at: Option<usize>) -> Result<()> {
        if self.tape.live.is_some() {
            return Err(live::BUSY.into());
        }
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let has = |i: &usize| !doc.playlists(*i).is_empty();
        let own = at.or_else(|| self.chosen().into_iter().find(has));
        let own = || own.filter(has).ok_or("select an audio track first");
        let owner = |i: usize| Owner {
            mark: doc.tracks[i].props.mark.id(),
            title: doc.title(i).to_owned(),
        };
        match act {
            Act::Instrument => {
                let at = at.ok_or("choose an instrument track")?;
                let original = self
                    .original
                    .as_ref()
                    .ok_or("open the original PTX session")?;
                let rows = original.instrument_choices(doc, at)?;
                if rows.is_empty() {
                    return Err("No compatible alternate. Use the same MIDI view on both unfrozen tracks with unlocked, ungrouped clips and standard track ends.".into());
                }
                self.board.dialog = Some(board::Dialog::Instrument {
                    before: Box::new(doc.clone()),
                    at,
                    rows,
                    pick: None,
                });
                Ok(())
            }
            Act::Name { copy } => {
                let own = own()?;
                let naming = Naming {
                    track: owner(own),
                    copy,
                    name: doc.playlist_name(own)?,
                    fresh: true,
                };
                self.board.dialog = Some(board::Dialog::Playlist(naming));
                Ok(())
            }
            Act::Rename => {
                let naming = names::Naming::new(doc, own()?);
                self.board.dialog = Some(board::Dialog::Name(naming));
                Ok(())
            }
            Act::Unused => {
                let own = own()?;
                let rows = unused(doc, own);
                if rows.is_empty() {
                    return Err("this track has no unused playlists".into());
                }
                let unused = Unused {
                    track: owner(own),
                    rows,
                    picked: BTreeSet::new(),
                    from: 0,
                };
                self.board.dialog = Some(board::Dialog::Unused(unused));
                Ok(())
            }
            Act::Fresh { copy, every } => {
                let mut tracks = match (every, at) {
                    (true, _) => doc.rows().collect(),
                    (_, Some(own)) => BTreeSet::from([own]),
                    _ => self.chosen(),
                };
                tracks.retain(|i| has(i) && doc.is_shown(*i));
                self.new_playlists(&tracks, None, copy)
            }
            Act::Show(lane) => {
                let own = own()?;
                self.playlists("Changed the playlist", |d| d.choose_playlist(own, lane))
            }
            Act::Step(later) => {
                let mut tracks = at.map_or_else(|| self.chosen(), |own| BTreeSet::from([own]));
                tracks.retain(has);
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
    /// Where the track of a dialog is now.
    fn marked(&self, Owner { mark, .. }: &Owner) -> Result<usize> {
        let mut all = self.doc.iter().flat_map(|d| &d.tracks);
        let own = all.position(|t| mark.is_some() && t.props.mark.id() == *mark);
        Ok(own.ok_or("this track is gone")?)
    }
    pub(super) fn put_playlist(&mut self, naming: &Naming) -> Result<()> {
        let own = self.marked(&naming.track)?;
        self.new_playlists(&BTreeSet::from([own]), Some(&naming.name), naming.copy)
    }
    /// The one edit of playlists that is no step to undo. So the track has to have
    /// the very lanes that were shown, under the names they were shown with.
    pub(super) fn delete_unused(&mut self, asked: &Unused) -> Result<()> {
        let own = self.marked(&asked.track)?;
        let doc = self.doc.as_ref().ok_or("open a session")?;
        if doc.title(own) != asked.track.title || unused(doc, own) != asked.rows {
            return Err("the playlists have changed. Open Delete Unused again.".into());
        }
        let lanes = asked.picked.iter().map(|&n| {
            let (mark, _) = asked.rows.get(n)?;
            let mut all = doc.playlists(own).into_iter().map(|l| l.lane);
            all.find(|&i| mark.is_some() && doc.tracks[i].props.mark.id() == *mark)
        });
        let lanes = lanes.collect::<Option<BTreeSet<_>>>();
        let lanes = lanes.ok_or("this playlist is gone")?;
        let done = "Deleted unused playlists";
        self.playlists(done, |d| d.delete_playlists(own, &lanes))?;
        // An older state would still have them.
        self.history.clear();
        Ok(())
    }
    /// Playback goes on. What is selected stays selected, on the same tracks and
    /// with the same end to move. Of a clip that is gone its time stays.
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
        let places = next.places_since(&before);
        let place = |i: usize| match &places {
            Some(all) => all.get(i).copied().flatten(),
            None => Some(i),
        };
        let clip = self.selection.and_then(|(t, c)| {
            let to = place(t)?;
            (before.tracks[t].clips == next.tracks[to].clips).then_some((to, c))
        });
        let area = || Some(self.area().ok()?.span());
        let span = match (&self.span, clip) {
            (Some(span), _) => Some(span.clone()),
            (None, Some(_)) => None,
            _ => self.selection.and_then(|_| area()),
        };
        let span = span.and_then(|s| s.moved(place, |i| board::seen(&before, i)));
        let target = self.paste_target.or(self.selection.map(|s| s.0));
        let target = target.and_then(place);
        let chosen = self.board.chosen.iter().filter_map(|&i| place(i)).collect();
        self.editing.carry = true;
        let taken = self.refresh(next, self.path.clone(), self.pool.clone());
        self.editing.carry = false;
        taken?;
        self.history.record(before);
        self.choose(chosen);
        (self.span, self.selection, self.paste_target) = (span, clip, target);
        self.status = done.into();
        Ok(())
    }
}
/// The mark and name of every playlist of a track that is not showing.
fn unused(doc: &Session, track: usize) -> Vec<(Option<u64>, String)> {
    let lanes = doc.playlists(track).into_iter().filter(|l| l.aside);
    let mark = |i: usize| doc.tracks[i].props.mark.id();
    lanes.map(|l| (mark(l.lane), l.name)).collect()
}

#[cfg(test)]
#[path = "playlists_tests.rs"]
mod tests;
