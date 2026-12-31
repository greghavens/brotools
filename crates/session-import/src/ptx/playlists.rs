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
use brotools_engine::{Kind as Track, Session, Take};
use std::collections::BTreeSet;

struct Owner {
    /// What the track is, which goes by its strip if that has two sides.
    main: [u64; 2],
    /// The rows of its other playlists.
    others: Vec<u64>,
}
/// The tracks that have several, if the document says so in a way that is known.
fn owners(raw: &[u8], doc: &Document) -> Vec<Owner> {
    let (Ok(c), Ok(Some(mixer))) = (Container::parse(raw), &doc.mixer) else {
        return vec![];
    };
    let Ok(numbers) = Numbers::read(&c, doc) else {
        return vec![];
    };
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
                others: others.into_iter().map(place).collect(),
            });
        }
    }
    out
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
    for owner in owners(raw, &doc) {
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
        if !others.iter().all(|&o| whole(o)) {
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
            new.take = take(lane);
            (new.props.aside, new.props.playlist) = (true, Some(lane));
            new.props.within = within;
            *old = new;
        }
    }
    let spare = spares(&doc);
    let left = session.tracks.iter();
    left.filter(|t| t.origin.is_some_and(|o| spare.contains(&o)))
        .map(|t| t.name.clone())
        .collect()
}
/// The opposite, for the writer: every playlist that has a row in the document is a track
/// again. `before` is the session as it was read, with the sides joined.
pub(super) fn unfold(now: &mut Session, before: &Session, raw: &[u8], doc: &Document) {
    let spare = spares(doc);
    let place = |origin| before.tracks.iter().position(|t| t.origin == origin);
    // Rows stay in their order behind all tracks.
    let put = |now: &mut Session, row: brotools_engine::Track| {
        let own = place(row.origin);
        let mut all = now.tracks.iter();
        let behind =
            all.position(|t| t.origin.is_some_and(|o| spare.contains(&o)) && place(t.origin) > own);
        let behind = behind.unwrap_or(now.tracks.len());
        now.tracks.insert(behind, row);
    };
    let mains = now.tracks.iter().filter_map(|t| t.take);
    let mains = mains.filter(|t| t.lane == 0).map(|t| t.group);
    let mains = mains.collect::<BTreeSet<_>>();
    now.tracks
        .retain(|t| !t.props.aside || t.take.is_some_and(|t| mains.contains(&t.group)));
    for owner in owners(raw, doc) {
        let Some(main) = at(now, &owner.main) else {
            // The document cannot give up a track with several, so all of them stay.
            for i in owner.others.iter().filter_map(|o| at(before, &[*o])) {
                if at(now, &[before.tracks[i].origin.unwrap_or_default()]).is_none() {
                    put(now, before.tracks[i].clone());
                }
            }
            continue;
        };
        let Some(own) = now.tracks[main].take.filter(|t| t.lane == 0) else {
            continue;
        };
        let mut rows = owner.others.iter();
        let rows = rows.by_ref().filter_map(|o| at(before, &[*o]));
        let mut rows = rows.map(|i| before.tracks[i].clone()).collect::<Vec<_>>();
        let mut lanes = Vec::new();
        now.tracks.retain_mut(|t| {
            let other = t.props.aside && t.take.is_some_and(|t| t.group == own.group);
            if other && lanes.len() < rows.len() {
                lanes.push(std::mem::replace(
                    t,
                    super::track(String::new(), 0., vec![]),
                ));
                return false;
            }
            true
        });
        // Those that did not change find their own rows first.
        lanes.sort_by_key(|l| !rows.iter().any(|r| r.name == l.name));
        for lane in lanes {
            let same = rows.iter().position(|r| r.name == lane.name);
            let mut row = rows.remove(same.unwrap_or(0));
            (row.name, row.clips) = (lane.name, lane.clips);
            put(now, row);
        }
        let rest = now.tracks.iter();
        let mut rest = rest.filter(|t| t.take.is_some_and(|t| t.group == own.group));
        if rest.all(|t| t.take == Some(own))
            && let Some(main) = at(now, &owner.main)
        {
            let track = &mut now.tracks[main];
            (track.take, track.props.playlist) = (None, None);
        }
    }
}
