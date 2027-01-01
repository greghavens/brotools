//! Names for undo steps, read from what changed between two states.
use crate::{Clip, Session, Track, plugins::Insert};

/// What one edit did, and to which track when it was only one.
pub(crate) fn name(before: &Session, after: &Session) -> String {
    let (old, new) = (&before.tracks, &after.tracks);
    let rows = |d: &Session| d.tracks.iter().filter(|t| !t.props.aside).count();
    let (was, is) = (rows(before), rows(after));
    let shows = |d: &Session| {
        let tracks = d.tracks.iter().filter(|t| !t.props.aside);
        tracks.map(|t| t.props.playlist).collect::<Vec<_>>()
    };
    if was == is && (old.len() != new.len() || shows(before) != shows(after)) {
        return match new.len() > old.len() {
            true => "New Playlist".into(),
            false => "Change Playlist".into(),
        };
    }
    if was != is {
        let (more, count) = (is > was, is.abs_diff(was));
        let what = if more { "New Track" } else { "Delete Track" };
        return match count {
            1 => what.into(),
            _ => format!("{what}s"),
        };
    }
    if before.sample_rate != after.sample_rate {
        return "Sample Rate".into();
    }
    if old != new {
        let mut rest = new.iter().collect::<Vec<_>>();
        let plain = |t: &Track| {
            let mut t = t.clone();
            t.props.within = None;
            t
        };
        let moved = |t: &Track| {
            let at = rest.iter().position(|n| plain(n) == plain(t));
            at.map(|n| rest.swap_remove(n)).is_some()
        };
        if old.iter().zip(new).any(|(a, b)| plain(a) != plain(b)) && old.iter().all(moved) {
            return "Move Tracks".into();
        }
    }
    let changed: Vec<_> = old.iter().zip(new).filter(|(a, b)| a != b).collect();
    let mut kinds = Vec::new();
    if before.locations != after.locations {
        kinds.push("Memory Locations");
    }
    let mut prior = before.grouping.uncolored();
    if before.grouping.project_notes != after.grouping.project_notes {
        kinds.push("Project Notes");
        prior.project_notes = after.grouping.project_notes.clone();
    }
    if prior.tempo_links != after.grouping.tempo_links {
        kinds.push("Tempo interpolation");
        prior.tempo_links.clone_from(&after.grouping.tempo_links);
    }
    if prior.manual_tempo != after.grouping.manual_tempo {
        kinds.push("Manual Tempo");
        prior.manual_tempo = after.grouping.manual_tempo;
    }
    if prior.film != after.grouping.film {
        kinds.push("Feet+Frames");
        prior.film = after.grouping.film;
    }
    if prior != after.grouping.uncolored() {
        kinds.push("Groups");
    }
    if before.grouping.coding != after.grouping.coding {
        kinds.push("Color Coding");
    }
    if changed.is_empty() && before.loose != after.loose {
        kinds.push("Clip List");
    }
    // Along with something else it only makes room for that.
    if changed.is_empty() && before.minimum_frames != after.minimum_frames {
        kinds.push("Session Length");
    }
    if changed.iter().any(|(a, b)| a.clips != b.clips) {
        kinds.push(clips(&changed));
    }
    let frozen = |t: &Track| t.frozen.is_some();
    match changed.iter().find(|(a, b)| frozen(a) != frozen(b)) {
        Some((_, b)) if frozen(b) => kinds.push("Freeze"),
        Some(_) => kinds.push("Unfreeze"),
        None => {}
    }
    type Differs = fn(&Track, &Track) -> bool;
    let fields: [(&str, Differs); 21] = [
        ("Rename Track", |a, b| a.name != b.name),
        ("Volume", |a, b| a.gain != b.gain),
        ("Pan", |a, b| a.balance != b.balance || a.pan != b.pan),
        ("Mute", |a, b| a.mute != b.mute),
        ("Trim Mode", |a, b| {
            a.props.automation.trim != b.props.automation.trim
        }),
        ("Volume Automation", |a, b| a.gain_points != b.gain_points),
        ("Mute Automation", |a, b| a.mute_points != b.mute_points),
        ("Pan Automation", |a, b| a.pan_points != b.pan_points),
        ("Inserts", |a, b| bare(a) != bare(b)),
        ("Plug-In Automation", |a, b| {
            let moves = |t: &Track| {
                t.inserts
                    .iter()
                    .map(|i| i.moves.clone())
                    .collect::<Vec<_>>()
            };
            bare(a) == bare(b) && moves(a) != moves(b)
        }),
        ("Automation Safe", |a, b| {
            let safe = |t: &Track| {
                let sends = t.routing.sends.iter().map(|s| s.safe);
                let sends = sends.collect::<Vec<_>>();
                let inserts = t.inserts.iter().map(|i| i.safe).collect::<Vec<_>>();
                (t.props.automation.safe, sends, inserts)
            };
            // One that comes, goes or moves takes its own along.
            let alike = bare(a) == bare(b) && a.unguarded().routing == b.unguarded().routing;
            alike && safe(a) != safe(b)
        }),
        ("Routing", |a, b| {
            a.routing != b.routing && a.unguarded().routing != b.unguarded().routing
        }),
        ("MIDI", |a, b| a.midi != b.midi),
        ("Make Active or Inactive", |a, b| {
            a.props.inactive != b.props.inactive
        }),
        ("Show or Hide Tracks", |a, b| {
            a.props.hidden != b.props.hidden
        }),
        ("MIDI Input", |a, b| a.props.listen != b.props.listen),
        ("MIDI Output", |a, b| a.props.outlets != b.props.outlets),
        ("MIDI Program", |a, b| a.props.program != b.props.program),
        ("Track Color", |a, b| a.props.color != b.props.color),
        ("Folders", |a, b| {
            (a.props.folder, a.props.within) != (b.props.folder, b.props.within)
        }),
        ("Groups", |a, b| {
            (&a.props.groups, a.props.vca) != (&b.props.groups, b.props.vca)
        }),
    ];
    for (name, differs) in fields {
        if changed.iter().any(|(a, b)| differs(a, b)) {
            kinds.push(name);
        }
    }
    kinds.dedup();
    let what = match kinds[..] {
        [] => "Edit",
        [only] => only,
        _ => "Several Changes",
    };
    match changed[..] {
        [(_, track)] => format!("{what} · {}", track.name),
        _ => what.into(),
    }
}

fn clips(changed: &[(&Track, &Track)]) -> &'static str {
    let frames = |clips: &[Clip]| clips.iter().map(|c| u128::from(c.frames)).sum::<u128>();
    let (mut old, mut new, mut before, mut after) = (0, 0, 0, 0);
    for (a, b) in changed {
        (old, new) = (old + a.clips.len(), new + b.clips.len());
        (before, after) = (before + frames(&a.clips), after + frames(&b.clips));
    }
    if new > old {
        // Clearing the middle of a clip leaves more clips and less audio.
        return match after.cmp(&before) {
            std::cmp::Ordering::Equal => "Separate Clips",
            std::cmp::Ordering::Less => "Clear Clips",
            std::cmp::Ordering::Greater => "Add Clips",
        };
    }
    if new < old {
        return "Clear Clips";
    }
    if changed.iter().any(|(a, b)| a.clips.len() != b.clips.len()) {
        return "Move Clips";
    }
    let pairs = changed
        .iter()
        .flat_map(|(a, b)| a.clips.iter().zip(&b.clips));
    let mut kinds: Vec<_> = pairs
        .filter(|(a, b)| a != b)
        .map(|(a, b)| clip(a, b))
        .collect();
    kinds.sort_unstable();
    kinds.dedup();
    match kinds[..] {
        [only] => only,
        _ => "Edit Clips",
    }
}
fn clip(a: &Clip, b: &Clip) -> &'static str {
    let moved = Clip {
        start: b.start,
        ..a.clone()
    };
    let trimmed = Clip {
        offset: b.offset,
        frames: b.frames,
        fades: b.fades,
        ..moved.clone()
    };
    let muted = Clip {
        muted: b.muted,
        ..a.clone()
    };
    let louder = Clip {
        gain: b.gain,
        ..a.clone()
    };
    let faded = Clip {
        fades: b.fades,
        ..a.clone()
    };
    let mut colored = a.clone();
    colored.props.color = b.props.color;
    for (made, name) in [
        (colored, "Clip Color"),
        (moved, "Move Clips"),
        (muted, "Mute Clips"),
        (louder, "Clip Gain"),
        (faded, "Fades"),
        (trimmed, "Trim Clips"),
    ] {
        if made == *b {
            return name;
        }
    }
    "Edit Clips"
}
/// The plug-ins without what moves in them.
fn bare(track: &Track) -> Vec<Insert> {
    let bare = |i: &Insert| Insert {
        moves: Default::default(),
        safe: false,
        ..i.clone()
    };
    track.inserts.iter().map(bare).collect()
}
