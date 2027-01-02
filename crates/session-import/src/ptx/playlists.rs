//! Playlists of audio tracks that are not showing. The document has them as rows behind
//! those of the tracks, and the strip of each track lists its own. While the session is
//! open they belong to their track. The writer has them as tracks again, as it reads them.
use super::{
    container::Container,
    document::Document,
    mixer::Kind,
    numbers::Numbers,
    save::{Origin, origin},
};
use brotools_engine::{Kind as Track, Result, Session, Take};
use std::collections::{BTreeMap, BTreeSet};

struct Owner {
    /// What the track is, which goes by its strip if that has two sides.
    main: [u64; 2],
    /// The rows of its other playlists.
    others: Vec<u64>,
    /// The right sides of all of them. None is left once the sides are joined.
    rights: Vec<u64>,
}
/// The tracks that have several, if the document says so in a way that is known.
fn owners(raw: &[u8], doc: &Document) -> (Vec<Owner>, BTreeMap<u64, String>) {
    let (Ok(c), Ok(Some(mixer))) = (Container::parse(raw), &doc.mixer) else {
        return Default::default();
    };
    let Ok(numbers) = Numbers::for_playlists(&c, doc) else {
        return Default::default();
    };
    // Native playlists only hold audio. Identify instrument alternates in
    // the open report, keeping their original names and muted playback.
    let mut parents = BTreeMap::new();
    for (strip, instrument) in mixer
        .strips
        .iter()
        .enumerate()
        .filter(|(_, s)| s.kind == Kind::Instrument)
    {
        for row in numbers.others(strip) {
            parents.insert(origin(Origin::Midi, row), instrument.name.clone());
        }
    }
    let mut firsts = vec![0];
    for track in &doc.tracks {
        firsts.push(firsts[firsts.len() - 1] + track.channels.len());
    }
    let place = |row: usize| origin(Origin::Audio, firsts[row]);
    let width = |row: usize| doc.tracks[row].channels.len();
    let strips = mixer.strips.iter().enumerate();
    let audio = strips.filter(|(_, s)| s.kind == Kind::Audio);
    let mut out = Vec::new();
    for (row, (strip, _)) in audio.enumerate() {
        let others = numbers.others(strip);
        let fits = others
            .iter()
            .all(|&o| o < doc.tracks.len() && width(o) == width(row));
        if !others.is_empty() && fits && width(row) <= 2 {
            out.push(Owner {
                main: [place(row), origin(Origin::Strip, strip)],
                rights: match width(row) {
                    2 => {
                        let rows = others.iter().copied().chain([row]);
                        rows.map(|r| origin(Origin::Audio, firsts[r] + 1)).collect()
                    }
                    _ => vec![],
                },
                others: others.into_iter().map(place).collect(),
            });
        }
    }
    (out, parents)
}
pub(super) fn instrument_pairs(raw: &[u8]) -> Result<Vec<(u64, u64)>> {
    let doc = Document::decode(raw)?;
    let container = Container::parse(raw)?;
    let numbers = Numbers::for_playlists(&container, &doc)?;
    let mixer = doc
        .mixer
        .as_ref()
        .ok()
        .and_then(|m| m.as_ref())
        .ok_or("missing instrument mixer")?;
    let instruments = mixer
        .strips
        .iter()
        .enumerate()
        .filter(|(_, s)| s.kind == Kind::Instrument);
    let count = instruments.clone().count();
    let mut pairs = Vec::new();
    for (row, (strip, _)) in instruments.enumerate() {
        let main = origin(Origin::Midi, row);
        for other in numbers.others(strip) {
            let alt = origin(Origin::Midi, other);
            if other >= count && other < doc.midi_playlists.len() {
                pairs.push((main, alt));
            }
        }
    }
    let mut counts = std::collections::BTreeMap::new();
    for &(_, alt) in &pairs {
        *counts.entry(alt).or_insert(0usize) += 1;
    }
    pairs.retain(|(_, alt)| counts[alt] == 1);
    Ok(pairs)
}
pub(super) fn instrument_pair(raw: &[u8], a: u64, b: u64) -> Result<()> {
    if instrument_pairs(raw)?
        .iter()
        .any(|&pair| pair == (a, b) || pair == (b, a))
    {
        Ok(())
    } else {
        Err("select one instrument and its verified alternate playlist".into())
    }
}
fn at(session: &Session, origins: &[u64]) -> Option<usize> {
    let own = |t: &brotools_engine::Track| t.origin.is_some_and(|o| origins.contains(&o));
    session.tracks.iter().position(own)
}

/// What rows of playlists that are not showing become, if they are tracks.
fn spares(doc: &Document) -> BTreeSet<u64> {
    let Ok(Some(mixer)) = &doc.mixer else {
        return BTreeSet::new();
    };
    let count = |kind| mixer.strips.iter().filter(|s| s.kind == kind).count();
    let ahead = doc.tracks.iter().take(count(Kind::Audio));
    let audio = ahead.map(|t| t.channels.len()).sum::<usize>();
    let all = doc.tracks.iter().map(|t| t.channels.len()).sum::<usize>();
    let audio = (audio..all).map(|n| origin(Origin::Audio, n));
    let notes =
        (count(Kind::Instrument)..doc.midi_playlists.len()).map(|n| origin(Origin::Midi, n));
    audio.chain(notes).collect()
}
/// Gives each track its other playlists, in a session whose sides are joined. Returns
/// the names of those that stay tracks.
pub(crate) fn fold(session: &mut Session, raw: &[u8]) -> Vec<String> {
    let Ok(doc) = Document::decode(raw) else {
        return vec![];
    };
    let (audio, parents) = owners(raw, &doc);
    for owner in audio {
        let whole = |i: usize| {
            let track = &session.tracks[i];
            track.kind() == Track::Audio && track.take.is_none()
        };
        let others = owner.others.iter().map(|o| at(session, &[*o]));
        let Some(others) = others.collect::<Option<Vec<_>>>() else {
            continue;
        };
        let Some(main) = at(session, &owner.main).filter(|&m| whole(m)) else {
            continue;
        };
        if !others.iter().all(|&o| whole(o)) || at(session, &owner.rights).is_some() {
            // Sides that differ are tracks of their own.
            continue;
        }
        let groups = session.tracks.iter().filter_map(|t| t.take);
        let group = groups.map(|t| t.group).max().unwrap_or(0).saturating_add(1);
        let take = |lane| {
            Some(Take {
                group,
                lane,
                side: 0,
            })
        };
        let track = &mut session.tracks[main];
        (track.take, track.props.playlist) = (take(0), Some(0));
        let within = track.props.within;
        for (lane, i) in (1..).zip(others) {
            let old = &mut session.tracks[i];
            let name = std::mem::take(&mut old.name);
            let mut new = super::track(name, 0., std::mem::take(&mut old.clips));
            // Whatever playlist is in it later, the lane stays this row.
            new.origin = old.origin;
            new.take = take(lane);
            (new.props.aside, new.props.playlist) = (true, Some(lane));
            new.props.within = within;
            *old = new;
        }
    }
    let spare = spares(&doc);
    let left = session.tracks.iter();
    left.filter(|t| !t.props.aside && t.origin.is_some_and(|o| spare.contains(&o)))
        .map(|t| match t.origin.and_then(|o| parents.get(&o)) {
            Some(parent) => format!("{} (instrument {})", t.name, parent),
            None => t.name.clone(),
        })
        .collect()
}
/// The opposite, for the writer: every lane that is a row of the document is a track
/// again. `before` is the session as it was read, with the sides joined.
pub(super) fn unfold(now: &mut Session, before: &Session, doc: &Document) -> Result<()> {
    let spare = spares(doc);
    let place = |origin| before.tracks.iter().position(|t| t.origin == origin);
    let mains = now.tracks.iter().filter_map(|t| t.take);
    let mains = mains.filter(|t| t.lane == 0).map(|t| t.group);
    let mains = mains.collect::<BTreeSet<_>>();
    let mut rows = Vec::new();
    let mut groups = BTreeSet::new();
    let mut gone = Vec::new();
    now.tracks.retain_mut(|t| {
        let Some(take) = t.take.filter(|_| t.props.aside) else {
            return true;
        };
        if !mains.contains(&take.group) {
            // Lanes go with their track.
            return false;
        }
        if t.origin.is_none() {
            return true;
        }
        match place(t.origin) {
            Some(old) => {
                let mut row = before.tracks[old].clone();
                row.name.clone_from(&t.name);
                row.clips.clone_from(&t.clips);
                rows.push((old, row));
                groups.insert(take.group);
            }
            None => gone.push(t.name.clone()),
        }
        false
    });
    let mut seen = BTreeSet::new();
    let tracks = now.tracks.iter().chain(rows.iter().map(|r| &r.1));
    let origins = tracks.filter_map(|t| Some((t.origin?, &t.name)));
    let twice = origins.filter(|(o, _)| spare.contains(o) && !seen.insert(*o));
    gone.extend(twice.map(|(_, name)| name.clone()));
    if !gone.is_empty() {
        return Err(format!(
            "nothing was saved. It is not clear which playlists of the file these are: {}. Save as a Bro Tools session, or open the file again",
            gone.join(", ")
        )
        .into());
    }
    rows.sort_by_key(|r| r.0);
    for (own, row) in rows {
        // Rows stay in their order behind all tracks.
        let mut all = now.tracks.iter();
        let behind = all.position(|t| {
            t.origin.is_some_and(|o| spare.contains(&o)) && place(t.origin) > Some(own)
        });
        now.tracks.insert(behind.unwrap_or(now.tracks.len()), row);
    }
    for group in groups {
        let own = |t: &&mut brotools_engine::Track| t.take.is_some_and(|t| t.group == group);
        let mut lanes = now.tracks.iter_mut().filter(own).collect::<Vec<_>>();
        if let [one] = &mut lanes[..] {
            (one.take, one.props.playlist) = (None, None);
        }
    }
    Ok(())
}
