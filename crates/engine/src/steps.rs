//! Names for undo steps, read from what changed between two states.
use crate::{Clip, Session, Track};

/// What one edit did, and to which track when it was only one.
pub(crate) fn name(before: &Session, after: &Session) -> String {
    let (old, new) = (&before.tracks, &after.tracks);
    if new.len() != old.len() {
        let (more, count) = (new.len() > old.len(), new.len().abs_diff(old.len()));
        let what = if more { "New Track" } else { "Delete Track" };
        return match count {
            1 => what.into(),
            _ => format!("{what}s"),
        };
    }
    if before.sample_rate != after.sample_rate {
        return "Sample Rate".into();
    }
    let changed: Vec<_> = old.iter().zip(new).filter(|(a, b)| a != b).collect();
    let mut kinds = Vec::new();
    if before.locations != after.locations {
        kinds.push("Memory Locations");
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
    let fields: [(&str, Differs); 9] = [
        ("Rename Track", |a, b| a.name != b.name),
        ("Volume", |a, b| a.gain != b.gain),
        ("Pan", |a, b| a.balance != b.balance || a.pan != b.pan),
        ("Mute", |a, b| a.mute != b.mute),
        ("Volume Automation", |a, b| a.gain_points != b.gain_points),
        ("Pan Automation", |a, b| a.pan_points != b.pan_points),
        ("Inserts", |a, b| a.inserts != b.inserts),
        ("Routing", |a, b| a.routing != b.routing),
        ("MIDI", |a, b| a.midi != b.midi),
    ];
    for (name, differs) in fields {
        if changed.iter().any(|(a, b)| differs(a, b)) {
            kinds.push(name);
        }
    }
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
    for (made, name) in [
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
