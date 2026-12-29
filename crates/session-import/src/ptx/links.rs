//! Which track of one document is which in another one made from it. Tracks of a
//! session know their place in the document they were opened from. After a save
//! that moved tracks, the places in the file are other ones.
use super::{
    desk,
    document::Document,
    mixer::{Id, Kind},
    save::{Origin, origin},
};
use brotools_engine::Session;
use std::collections::BTreeMap;

/// A track by what stays with it.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Key {
    Strip(Id),
    Rack(Id),
    /// A channel of an audio track.
    Audio(Id, usize),
    Midi(Id),
    /// Playlists behind those of the tracks have no identifier. They are known
    /// by how many of them there are, their place among them and the channel.
    SpareAudio(usize, usize, usize),
    SpareMidi(usize, usize),
}
/// The place of every track, by its key. Two tracks with one key are none.
fn keys(doc: &Document) -> Option<BTreeMap<Key, Option<u64>>> {
    let mixer = doc.mixer.as_ref().ok()?.as_ref()?;
    if !desk::matches(mixer, doc) {
        return None;
    }
    let mut out = BTreeMap::new();
    let mut add = |key, kind, place| {
        let place = Some(origin(kind, place));
        out.entry(key).and_modify(|p| *p = None).or_insert(place);
    };
    let ids = |kind| {
        let strips = mixer.strips.iter().filter(move |s| s.kind == kind);
        strips.map(|s| s.id).collect::<Vec<_>>()
    };
    for (place, strip) in mixer.strips.iter().enumerate() {
        add(Key::Strip(strip.id), Origin::Strip, place);
        add(Key::Rack(strip.id), Origin::Rack, place);
    }
    let audio = ids(Kind::Audio);
    let mut place = 0;
    for (n, row) in doc.tracks.iter().enumerate() {
        for channel in 0..row.channels.len() {
            let key = match audio.get(n) {
                Some(id) => Key::Audio(*id, channel),
                None => {
                    let spare = doc.tracks.len() - audio.len();
                    Key::SpareAudio(spare, n - audio.len(), channel)
                }
            };
            add(key, Origin::Audio, place);
            place += 1;
        }
    }
    let midi = ids(Kind::Instrument);
    for n in 0..doc.midi_playlists.len() {
        let key = match midi.get(n) {
            Some(id) => Key::Midi(*id),
            None => Key::SpareMidi(doc.midi_playlists.len() - midi.len(), n - midi.len()),
        };
        add(key, Origin::Midi, n);
    }
    Some(out)
}
/// Whether all places mean the same in both.
fn alike(a: &Document, b: &Document) -> bool {
    let strips = |d: &Document| {
        let mixer = d.mixer.as_ref().ok().and_then(|m| m.as_ref());
        mixer.map(|m| m.strips.iter().map(|s| (s.id, s.kind)).collect::<Vec<_>>())
    };
    let widths = |d: &Document| {
        d.tracks
            .iter()
            .map(|t| t.channels.len())
            .collect::<Vec<_>>()
    };
    strips(a) == strips(b)
        && widths(a) == widths(b)
        && a.midi_playlists.len() == b.midi_playlists.len()
}

/// Places in one document and the same in another. None if they are the same.
pub(super) struct Links(Option<BTreeMap<u64, u64>>);
impl Links {
    pub fn between(from: &Document, to: &Document) -> Self {
        if alike(from, to) {
            return Self(None);
        }
        let (Some(from), Some(to)) = (keys(from), keys(to)) else {
            return Self(Some(BTreeMap::new()));
        };
        let same = |(key, a): (Key, Option<u64>)| Some((a?, (*to.get(&key)?)?));
        Self(Some(from.into_iter().filter_map(same).collect()))
    }
    /// Tracks without a place in the other document have none from then on.
    pub fn carry(&self, session: &mut Session) {
        let Some(places) = &self.0 else { return };
        for track in &mut session.tracks {
            track.origin = track.origin.and_then(|o| places.get(&o).copied());
        }
    }
}
