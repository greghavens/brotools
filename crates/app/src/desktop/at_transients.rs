//! Separate Clip at Transients: each selected track is cut where its own sounds
//! begin, once the search that Tab to Transients uses has found them.
use super::*;
use std::{collections::BTreeSet, ops::Range};

const CHANGED: &str = "The session or the selection changed, so nothing was separated";

/// What is to be cut, as it was when that was asked for.
pub(super) struct Cut {
    /// Milliseconds ahead of each sound.
    ahead: u32,
    path: PathBuf,
    doc: Session,
    tracks: BTreeSet<usize>,
    range: Range<u64>,
}
impl Studio {
    pub(super) fn separate_at_transients(&mut self, ahead: u32) {
        let asked = || -> Result<Cut> {
            let area = self.work()?;
            Ok(Cut {
                ahead,
                path: self.path.clone(),
                doc: self.doc.clone().ok_or("open a session")?,
                tracks: area.tracks,
                range: area.range,
            })
        };
        match asked() {
            Ok(cut) => {
                self.tabbing.cut = Some(cut);
                self.run_cut();
            }
            Err(e) => self.status = format!("Error · {e}"),
        }
    }
    /// Makes the cuts that were asked for, once all transients are known.
    pub(super) fn run_cut(&mut self) {
        let Some(cut) = self.tabbing.cut.take() else {
            return;
        };
        let same = |a: edits::Area| a.tracks == cut.tracks && a.range == cut.range;
        if self.path != cut.path
            || self.doc.as_ref() != Some(&cut.doc)
            || !self.work().is_ok_and(same)
        {
            self.status = CHANGED.into();
            return;
        }
        let found = match self.hits(&cut.doc.linked(cut.tracks.iter().copied())) {
            Ok(found) => found,
            Err(missing) => {
                match self.look_through(missing) {
                    Ok(()) => {
                        self.tabbing.cut = Some(cut);
                        self.status = tabbing::SEARCH.into();
                    }
                    Err(e) => self.status = format!("Error · {e}"),
                }
                return;
            }
        };
        let ahead = self.frames_of(cut.ahead);
        match cut.doc.transient_cuts(&found, &cut.range, ahead) {
            Ok(cuts) if cuts.is_empty() => {
                self.status = "No transients to separate at in the selection".into();
            }
            Ok(cuts) => self.action(Action::Command(edits::Command::SeparateAt(cuts))),
            Err(e) => self.status = format!("Error · {e}"),
        }
    }
}

#[cfg(test)]
#[path = "at_transients_tests.rs"]
mod tests;
