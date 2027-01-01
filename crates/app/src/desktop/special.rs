//! Cut, Copy, Paste and Clear Special: automation and controllers without the
//! clips and notes they belong to.
use super::*;
use brotools_engine::{Automation, Kind, Missing, Moves, Paste, Phrase};
use std::{collections::BTreeSet, ops::Range};

/// What an edit of automation alone does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Special {
    Clear(Moves),
    /// Put in what was copied, once or as often as it fits.
    Paste {
        fill: bool,
    },
    /// Add copied notes and controllers to those that are there.
    Merge,
    Markers,
    Thin,
    /// Put what was copied in a lane into the one that is selected.
    ToCurrent,
}
/// Automation and controllers of a stretch, by track.
pub(super) struct Curves {
    frames: u64,
    rows: Vec<Row>,
}
struct Row {
    /// Left or right side of a pair, or 0.
    side: u8,
    /// Whether the track plays notes, which go with controllers.
    notes: bool,
    automation: Automation,
    controllers: Option<Phrase>,
}
fn side(doc: &Session, i: usize) -> u8 {
    doc.tracks[i].take.map_or(0, |t| t.side)
}
/// All tracks that a selection on these reaches, of any kind: never a hidden
/// one, and both sides of a pair or neither.
pub(super) fn reach(doc: &Session, tracks: impl IntoIterator<Item = usize>) -> BTreeSet<usize> {
    let own = tracks.into_iter().filter(|&i| i < doc.tracks.len());
    let own = own.filter(|&i| board::seen(doc, i)).collect();
    let mut all = doc.edit_tracks(&own);
    all.extend(doc.linked(all.iter().copied()));
    all.retain(|&i| doc.is_shown(i) && doc.linked([i]).iter().all(|&n| doc.is_shown(n)));
    all
}

/// The controllers in a range, if there are any. One too short for a tick has
/// none.
fn steering(doc: &Session, i: usize, range: &Range<u64>, what: Moves) -> Option<Phrase> {
    let all = doc.copy_controllers(i, range.clone(), what).ok()?;
    (!all.is_empty()).then_some(all)
}

impl Curves {
    pub fn copy(
        doc: &Session,
        tracks: &BTreeSet<usize>,
        range: &Range<u64>,
        what: Moves,
    ) -> Result<Self> {
        let mut rows = Vec::new();
        for &i in tracks {
            // Folders hold nothing of their own.
            if doc.tracks[i].kind() == Kind::Folder {
                continue;
            }
            let notes = doc.tracks[i].midi.is_some();
            let controllers = notes.then(|| steering(doc, i, range, what)).flatten();
            rows.push(Row {
                side: side(doc, i),
                notes,
                automation: doc.copy_automation(i, range.clone(), what)?,
                controllers,
            });
        }
        if rows
            .iter()
            .all(|r| r.automation.is_empty() && r.controllers.is_none())
        {
            return Err("no automation in the selection".into());
        }
        Ok(Self {
            frames: range.end - range.start,
            rows,
        })
    }
    /// The row for each track: one after the other, or a lone strip for all.
    fn fit(&self, doc: &Session, tracks: &BTreeSet<usize>) -> Result<Vec<(usize, &Row)>> {
        let rows = tracks.iter().copied();
        let rows = rows.filter(|&i| doc.tracks[i].kind() != Kind::Folder);
        let rows = rows.collect::<Vec<_>>();
        let fits =
            |i: usize, r: &Row| r.side == side(doc, i) && r.notes == doc.tracks[i].midi.is_some();
        if rows.len() == self.rows.len() {
            let all = rows.iter().copied().zip(&self.rows).collect::<Vec<_>>();
            if all.iter().all(|(i, r)| fits(*i, r)) {
                return Ok(all);
            }
        }
        let lone = self.rows.len() == 1 || self.rows.len() == 2 && self.rows[0].side != 0;
        let all = rows.iter().map(|&i| {
            let own = self.rows.iter().filter(|_| lone);
            own.clone().find(|r| fits(i, r)).map(|r| (i, r))
        });
        let all = all.collect::<Option<Vec<_>>>().filter(|a| !a.is_empty());
        all.ok_or_else(|| "the tracks here do not match the copied ones".into())
    }
    /// Returns what the tracks have no place for.
    fn paste(
        &self,
        doc: &mut Session,
        tracks: &BTreeSet<usize>,
        range: Range<u64>,
    ) -> Result<Missing> {
        let all = self.fit(doc, tracks)?;
        let missing = all
            .iter()
            .map(|(i, r)| r.automation.missing(&doc.tracks[*i]));
        let missing = missing.fold(Missing::default(), |all, own| all | own);
        let curves = all.iter().map(|(i, r)| (*i, &r.automation));
        doc.paste_automation(&curves.collect::<Vec<_>>(), range.clone())?;
        for (i, row) in all {
            if let Some(new) = &row.controllers {
                doc.paste_controllers(i, range.clone(), new)?;
            }
        }
        Ok(missing)
    }
    pub fn steers(&self) -> bool {
        self.rows.iter().any(|r| r.controllers.is_some())
    }
    fn merge(&self, doc: &mut Session, tracks: &BTreeSet<usize>, at: u64) -> Result<()> {
        for (i, row) in self.fit(doc, tracks)? {
            if let Some(new) = &row.controllers {
                doc.paste_phrase(i, at, new, Paste::Merge)?;
            }
        }
        Ok(())
    }
}

impl Studio {
    /// The tracks and the time that automation is edited in.
    pub(super) fn stretch(&self) -> Result<(BTreeSet<usize>, Range<u64>)> {
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let (tracks, range) = match self.span.as_ref().filter(|_| self.ranged()) {
            Some(span) => (reach(doc, span.tracks()), span.range()),
            None => {
                // The tracks of the clip, with those that go along with them.
                let area = self.work()?;
                (reach(doc, area.tracks), area.range)
            }
        };
        match tracks.is_empty() {
            true => Err("select a range on a track first".into()),
            false => Ok((tracks, range)),
        }
    }
    pub(super) fn copy_special(&mut self, what: Moves, cut: bool) -> Result<()> {
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let (tracks, range) = self.stretch()?;
        let made = Curves::copy(doc, &tracks, &range, what)?;
        if cut {
            let before = self.doc.clone();
            self.command(edits::Command::Special(Special::Clear(what)))?;
            if self.doc == before {
                return Ok(());
            }
        }
        self.editing.label = true;
        self.clipboard = Some(clipboard::Audio::Curves(made));
        // Paste looks for notes first.
        self.editors.held = None;
        let done = if cut { "Cut" } else { "Copied" };
        self.status = format!("{done} automation");
        Ok(())
    }
    pub(super) fn holds_curves(&self) -> bool {
        matches!(self.clipboard, Some(clipboard::Audio::Curves(_)))
    }
    pub(super) fn holds_tune(&self) -> bool {
        self.clipboard.as_ref().is_some_and(|c| c.is_tune())
    }
    /// The tracks that automation is pasted on, and where.
    pub(super) fn landing(&self, doc: &Session) -> Result<(BTreeSet<usize>, u64)> {
        let tracks = match &self.span {
            Some(span) => reach(doc, span.tracks()),
            None => reach(doc, self.selection.map(|s| s.0).or(self.paste_target)),
        };
        let at = self.paste_place().start;
        match tracks.is_empty() {
            true => Err("click the target track first".into()),
            false => Ok((tracks, at)),
        }
    }
    /// Edit the session as told, and say what was done.
    pub(super) fn special(&self, doc: &mut Session, how: Special) -> Result<String> {
        let done = match how {
            Special::Clear(what) => {
                let (tracks, range) = self.stretch()?;
                doc.clear_automation(&tracks, range.clone(), what)?;
                let mut notes = tracks;
                // What has nothing to clear may be frozen.
                notes.retain(|&i| {
                    let own = doc.tracks[i].midi.is_some();
                    own && steering(doc, i, &range, what).is_some()
                });
                if !notes.is_empty() {
                    doc.clear_controllers(&notes, range, what)?;
                }
                "Cleared automation"
            }
            Special::Thin => {
                let (tracks, range) = self.stretch()?;
                let degree = self.preferences.usual.thin;
                let degree = degree.ok_or("the Degree of Thinning in the Preferences is None")?;
                doc.thin_automation(&tracks, range, Moves::All, degree)?;
                "Thinned automation"
            }
            // It goes through the lanes and never gets here.
            Special::ToCurrent => return Err("click in an automation lane first".into()),
            Special::Markers => {
                use brotools_engine::Location;
                let markers = self
                    .clipboard
                    .as_ref()
                    .map(clipboard::Audio::markers)
                    .unwrap_or_default();
                if markers.is_empty() {
                    return Err("copy a time selection containing markers first".into());
                }
                let at = self
                    .span
                    .as_ref()
                    .map_or_else(|| self.insertion(), |span| span.range().start);
                let used = doc
                    .locations
                    .iter()
                    .map(|l| l.number)
                    .collect::<BTreeSet<_>>();
                let mut available = (1..=u32::MAX).filter(|number| !used.contains(number));
                let mut draft = doc.locations.clone();
                for mut marker in markers.iter().cloned() {
                    marker.number = available.next().ok_or("no free marker number")?;
                    marker.start = at
                        .checked_add(marker.start)
                        .ok_or("marker exceeds the timeline")?;
                    draft.push(marker);
                }
                Location::validate(&draft)?;
                Location::check_latest(&doc.locations, &draft)?;
                draft.sort_by_key(|m| (m.start, m.number));
                doc.locations = draft;
                "Merged markers"
            }
            Special::Merge => {
                let held = self.clipboard.as_ref().ok_or("copy notes first")?;
                if let clipboard::Audio::Curves(held) = held {
                    let (tracks, at) = self.landing(doc)?;
                    held.merge(doc, &tracks, at)?;
                } else {
                    let track = self.span.as_ref().map(|s| held.upper(doc, s));
                    let track = track.or(self.selection.map(|s| s.0));
                    let track = track.or(self.paste_target);
                    let track = track.ok_or("click the target track first")?;
                    let at = self.paste_place().start;
                    let copies = held.tunes(doc, track)?;
                    if copies.is_empty() {
                        return Err("copy notes first".into());
                    }
                    for (i, new) in copies {
                        doc.paste_phrase(i, at, new, Paste::Merge)?;
                    }
                }
                "Merged MIDI"
            }
            Special::Paste { fill: true } if self.holds_tune() => {
                let held = self.clipboard.as_ref().ok_or("copy notes first")?;
                let span = self.span.as_ref().filter(|_| self.ranged());
                let span = span.ok_or("select a range to fill first")?;
                if !doc.holds_ticks(&span.range())? {
                    return Err(clipboard::SHORT.into());
                }
                for (i, new) in held.tunes(doc, held.upper(doc, span))? {
                    doc.paste_notes(i, span.range(), new, Paste::Replace)?;
                }
                "Pasted notes"
            }
            Special::Paste { fill } => {
                let Some(clipboard::Audio::Curves(held)) = &self.clipboard else {
                    return Err("copy automation first".into());
                };
                let (tracks, range) = if fill {
                    self.stretch()?
                } else {
                    let (tracks, at) = self.landing(doc)?;
                    let end = at.checked_add(held.frames);
                    (tracks, at..end.ok_or("paste exceeds the timeline")?)
                };
                let missing = held.paste(doc, &tracks, range)?;
                return Ok(format!("Pasted automation{}", follow::left_out(missing)));
            }
        };
        Ok(done.into())
    }
}

#[cfg(test)]
#[path = "special_tests.rs"]
mod tests;
