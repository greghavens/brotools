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
    /// The inserts of a master fader.
    Rack(Id),
    /// A channel of an audio track.
    Audio(Id, usize),
    Midi(Id),
    /// Playlists behind those of the tracks have no identifier. They are known
    /// by how many of them there are, their place among them and the channel.
    SpareAudio(usize, usize, usize),
    SpareMidi(usize, usize),
}
/// A track with its place in the document and the name that it has there.
struct Known<'a> {
    key: Key,
    place: u64,
    name: &'a str,
}
/// Every track, in an order that only depends on the shape of the document. None
/// if the mixer cannot be used, and then no track has an identifier.
fn tracks(doc: &Document) -> Option<Vec<Known<'_>>> {
    let mixer = doc.mixer.as_ref().ok()?.as_ref()?;
    if !desk::matches(mixer, doc) {
        return None;
    }
    let mut out = Vec::new();
    let mut add = |key, kind, place, name| {
        let place = origin(kind, place);
        out.push(Known { key, place, name });
    };
    let strips = |kind| {
        let strips = mixer.strips.iter().filter(move |s| s.kind == kind);
        strips.collect::<Vec<_>>()
    };
    for (place, strip) in mixer.strips.iter().enumerate() {
        add(Key::Strip(strip.id), Origin::Strip, place, &*strip.name);
        if strip.kind == Kind::Master {
            add(Key::Rack(strip.id), Origin::Rack, place, &*strip.name);
        }
    }
    let audio = strips(Kind::Audio);
    let mut place = 0;
    for (n, row) in doc.tracks.iter().enumerate() {
        for channel in 0..row.channels.len() {
            let key = match audio.get(n) {
                Some(strip) => Key::Audio(strip.id, channel),
                None => {
                    let spare = doc.tracks.len() - audio.len();
                    Key::SpareAudio(spare, n - audio.len(), channel)
                }
            };
            add(key, Origin::Audio, place, &*row.name);
            place += 1;
        }
    }
    let midi = strips(Kind::Instrument);
    for (n, row) in doc.midi_playlists.iter().enumerate() {
        let key = match midi.get(n) {
            Some(strip) => Key::Midi(strip.id),
            None => Key::SpareMidi(doc.midi_playlists.len() - midi.len(), n - midi.len()),
        };
        add(key, Origin::Midi, n, &*row.name);
    }
    Some(out)
}
/// Without identifiers there are only places and names. MIDI has no channels,
/// while an audio track can have none.
fn plain(doc: &Document) -> impl Iterator<Item = (&str, Option<usize>)> {
    let audio = doc
        .tracks
        .iter()
        .map(|t| (&*t.name, Some(t.channels.len())));
    audio.chain(doc.midi_playlists.iter().map(|p| (&*p.name, None)))
}

/// Marks the place of a track that is in no other document. The file has the
/// track, so it is none of those that opening makes up.
pub(super) const STRAY: u64 = 1 << 63;

/// Places in one document and the same in another. None if they are the same.
pub(super) struct Links(Option<Places>);
struct Places {
    tracks: BTreeMap<u64, u64>,
    /// The numbers that opening gives to the sides of stereo tracks. They come
    /// from the place of the left one.
    pairs: BTreeMap<u32, u32>,
}
impl Places {
    fn new(from: &Document, tracks: BTreeMap<u64, u64>) -> Self {
        let mut pairs = BTreeMap::new();
        let mut place = 0;
        for row in &from.tracks {
            let old = place as u32 + 1;
            // Numbers of pairs without a place are out of the way of all others.
            let new = match tracks.get(&origin(Origin::Audio, place)) {
                Some(to) => (to / 4) as u32 + 1,
                None => old | 1 << 31,
            };
            if row.channels.len() == 2 {
                pairs.insert(old, new);
            }
            place += row.channels.len();
        }
        Self { tracks, pairs }
    }
}
impl Links {
    pub fn between(from: &Document, to: &Document) -> Self {
        let (a, b) = match (tracks(from), tracks(to)) {
            (Some(a), Some(b)) => (a, b),
            (None, None) if plain(from).eq(plain(to)) => return Self(None),
            _ => return Self(Some(Places::new(from, BTreeMap::new()))),
        };
        fn count<'a>(all: &'a [Known]) -> BTreeMap<Key, Vec<&'a Known<'a>>> {
            let mut out = BTreeMap::<_, Vec<_>>::new();
            for one in all {
                out.entry(one.key).or_default().push(one);
            }
            out
        }
        let (a, b) = (count(&a), count(&b));
        let mut out = BTreeMap::new();
        for (key, here) in a {
            let Some(there) = b.get(&key) else { continue };
            // Tracks that share an identifier have to agree in all else.
            let single = here.len() == 1 && there.len() == 1;
            for one in here {
                let same = |t: &&&Known| (t.place, t.name) == (one.place, one.name);
                let twin = match single {
                    true => there.first(),
                    false => there.iter().find(same),
                };
                out.extend(twin.map(|t| (one.place, t.place)));
            }
        }
        Self(Some(Places::new(from, out)))
    }
    /// The same with places that are known from elsewhere.
    pub fn with(mut self, more: BTreeMap<u64, u64>) -> Self {
        if let Some(places) = &mut self.0 {
            places.tracks.extend(more);
        }
        self
    }
    /// The tempo stays with the MIDI track that showed it in the other document.
    pub fn conduct(&self, from: &mut Document) {
        let Some(places) = &self.0 else { return };
        let first = origin(Origin::Midi, 0);
        let is = |&n: &usize| places.tracks.get(&origin(Origin::Midi, n)) == Some(&first);
        let found = (0..from.midi_playlists.len()).find(is);
        from.conductor = found.unwrap_or(0);
    }
    /// Tracks without a place in the other document get one that no track has.
    pub fn carry(&self, session: &mut Session) {
        let Some(places) = &self.0 else { return };
        for take in session.tracks.iter_mut().filter_map(|t| t.take.as_mut()) {
            take.group = places.pairs.get(&take.group).copied().unwrap_or(take.group);
        }
        let link = |o: &mut u64| *o = places.tracks.get(o).copied().unwrap_or(*o | STRAY);
        let origins = session.tracks.iter_mut().filter_map(|t| t.origin.as_mut());
        origins.for_each(link);
    }
}
