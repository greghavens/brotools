//! What earlier versions left behind in files that they took tracks out of. It is only
//! told if the file has the very form that this leaves. Anything else is not known to be
//! wrong, and nothing here can say what the right bytes were.
use super::{container::Container, document::Document, marks};

/// What a document has that no longer fits its tracks.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Stale {
    /// Markers have bytes for more tracks than there are.
    pub markers: bool,
    /// Paths belong to a track that is not there.
    pub paths: bool,
    /// There are markers, and each has bytes for all tracks. If tracks moved, those can
    /// be wrong too, and nothing shows it.
    pub marked: bool,
}
impl Stale {
    pub(super) fn of(raw: &[u8]) -> Self {
        let read = || {
            let doc = Document::decode(raw).ok()?;
            let ids = doc.mixer.as_ref().ok()?.as_ref()?.strips.iter();
            let ids = ids.map(|s| s.id).collect::<Vec<_>>();
            let c = Container::parse(raw).ok()?;
            let counts = marks::counts(&c, ids.len()).unwrap_or_default();
            let owners = marks::owners(&c).unwrap_or_default();
            Some(Self {
                markers: counts.iter().any(|n| *n > ids.len()),
                paths: owners.iter().any(|o| !ids.contains(o)),
                marked: !counts.is_empty() && counts.iter().all(|n| *n >= ids.len()),
            })
        };
        read().unwrap_or_default()
    }
}
