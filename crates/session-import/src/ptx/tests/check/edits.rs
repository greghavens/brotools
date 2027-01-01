//! Clips, fades, notes and markers.
use super::{
    Counts, auxiliary, list,
    source::{Clip, MUSICAL, ORIGIN, QUARTER, Source},
    total, whole,
};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
};

/// The gain a line has at a place in the recording. Places are compared as whole
/// numbers, as large ones are not exact as `f64`.
fn drawn(line: &[Value], at: u64) -> f64 {
    let frame = |p: &Value| p["frame"].as_u64().unwrap();
    let gain = |p: &Value| p["gain"].as_f64().unwrap();
    let next = line.partition_point(|p| frame(p) <= at);
    match (next.checked_sub(1).map(|n| &line[n]), line.get(next)) {
        (Some(a), Some(b)) if a["step"] != true => {
            let part = (at - frame(a)) as f64 / (frame(b) - frame(a)) as f64;
            gain(a) + (gain(b) - gain(a)) * part
        }
        (Some(p), _) | (None, Some(p)) => gain(p),
        (None, None) => 1.,
    }
}
/// The converted position may be either neighbour for an exact half only.
fn rounds_to(at: f64, got: i64) -> bool {
    (at - got as f64).abs() <= 0.5 + 1e-6
}
/// The one edge a fade at this sample belongs to: the closest, then the
/// earliest, then the first listed.
fn nearest(edges: &[i64], at: i64) -> Option<usize> {
    let near = edges.iter().enumerate();
    let near = near.filter(|(_, e)| (*e - at).abs() <= 2);
    near.min_by_key(|&(n, &e)| ((e - at).abs(), e, n))
        .map(|(n, _)| n)
}
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Cross,
    Out,
    In,
}
struct Ramp {
    at: i64,
    kind: Kind,
    before: i64,
    length: i64,
}
#[derive(Clone, Copy, Default)]
struct Sides {
    explained: [bool; 2],
    crossed: [bool; 2],
}

pub fn audio(
    s: &Source,
    doc: &Value,
    report: &Value,
    project: &Path,
    recordings: &Path,
    counts: &mut Counts,
) {
    let clips = s.sounds();
    let fades = s.rows(0x2630, 0x262f).into_iter().map(|(a, _)| {
        let widths = s.d[a + 5];
        let (lo, hi) = (usize::from(widths & 15), usize::from(widths >> 4));
        let kind = match s.d[a + 8 + lo + hi] {
            1 => Kind::Cross,
            2 => Kind::Out,
            _ => Kind::In,
        };
        (kind, s.little(a + 8, lo), s.little(a + 8 + lo, hi))
    });
    let fades = fades.collect::<Vec<_>>();
    let lists = s.rows(0x1054, 0x1052);
    let warnings = list(report, "warnings");
    let mut refused = warnings
        .iter()
        .filter(|w| w["applied"] == "no")
        .collect::<Vec<_>>();
    // Refusals beyond the listing limit are known by number only.
    let mut unlisted = warnings
        .iter()
        .filter(|w| w["unlisted"] == "fade_no")
        .filter_map(|w| w["affected"].as_u64())
        .sum::<u64>();
    let mut tracks = list(doc, "tracks")
        .iter()
        .filter(|t| t.get("midi").is_none() && !auxiliary(t));
    // What a list of points was compared with. Clips share the list.
    let mut heard = HashSet::new();
    let mut media = BTreeMap::<usize, String>::new();
    for (a, _) in s.rows(0x1015, 0x1014) {
        let (_, at) = s.text(a);
        for side in 0..s.u32(at + 1) as usize {
            let lane = lists[usize::from(s.u16(at + 5 + 2 * side))];
            let track = tracks.next().expect("a track is missing");
            if s.u32(at + 1) == 2 {
                // Each channel of a stereo track plays on its own side.
                assert_eq!(track["balance"], [-1., 1.][side], "side of a channel");
                assert!(track["pan"].is_null(), "side of a channel");
            }
            let native = list(track, "clips");
            let mut events = Vec::<(f64, &Clip, bool)>::new();
            let mut ramps = Vec::new();
            for row in s.kids(lane, 0x1050) {
                let core = s.kids(row, 0x104f)[0];
                let item = s.u32(core.0 + 2) as usize;
                let place = s.frame(s.u64(core.0 + 7));
                match (s.d[core.1], s.d[core.1 + 1]) {
                    (1, 0) => *counts.entry("inactive fades").or_default() += 1,
                    (1, _) => {
                        let (kind, before, length) = fades[item];
                        let at = place.max(0.).round() as i64;
                        ramps.push(Ramp {
                            at,
                            kind,
                            before,
                            length,
                        });
                    }
                    (_, on) if clips[item].length > 0 => {
                        events.push((place, &clips[item], on == 0));
                    }
                    _ => {}
                }
            }
            assert_eq!(events.len(), native.len(), "clip count");
            let mut edits = Vec::new();
            for ((place, clip, muted), c) in events.iter().zip(native) {
                let head = clip.offset - whole(&c["offset"]);
                let tail = whole(&c["frames"]) - clip.length - head;
                edits.push([head, tail]);
                assert!(rounds_to(*place, whole(&c["start"]) + head), "placement");
                assert_eq!(c["muted"] == true, *muted);
                // At both ends, on every point and on the way.
                let line = list(&c["props"], "line");
                let (first, end) = (whole(&c["offset"]), whole(&c["frames"]));
                let native = format!("{} {}", c["gain"], c["props"]["line"]);
                let fresh = heard.insert((clip.gain.as_ptr(), native));
                let points = if fresh { &clip.gain[..] } else { &[] };
                *counts.entry("gain points").or_default() += points.len();
                // Nothing is ahead of a recording.
                let near = |p: &(u64, f64)| p.0.saturating_sub(1)..=p.0.saturating_add(1);
                let points = points.iter().flat_map(near);
                let way = (0..=64).map(|n| u64::try_from(first + (end - 1) * n / 64).unwrap());
                for at in points.chain(way) {
                    let level = c["gain"].as_f64().unwrap() * drawn(line, at);
                    assert!(
                        (level / clip.level(at)).log10().abs() * 20. < 0.05,
                        "clip gain"
                    );
                }
                *counts.entry("clip gains").or_default() += usize::from(!clip.gain.is_empty());
                *counts.entry("gain lines").or_default() += usize::from(!line.is_empty());
                let file = c["media"].as_str().unwrap();
                let known = media.entry(clip.media).or_insert_with(|| file.into());
                assert_eq!(known, file, "media identity");
                *counts.entry("clips").or_default() += 1;
            }
            let name = s.text(lane.0).0;
            let mut sides = vec![Sides::default(); native.len()];
            let mut crossed = HashMap::<(i64, i64), BTreeSet<i64>>::new();
            for ramp in &ramps {
                let [begins, ends] = carried(native, &edits, ramp);
                if ramp.kind == Kind::Cross {
                    let spots = crossed.entry((ramp.at, ramp.before)).or_default();
                    spots.extend(begins.iter().chain(&ends).map(|e| e.1));
                }
                let word = match ramp.kind {
                    Kind::Cross => "cross",
                    Kind::Out => "out",
                    Kind::In => "in",
                };
                let told = refused.iter().position(|w| {
                    w["track"] == name.as_str()
                        && w["channel"] == side
                        && w["fade"] == word
                        && w["length"] == ramp.length
                        && w["at"] == ramp.at
                });
                if let Some(n) = told {
                    refused.remove(n);
                    let none = begins.is_none() && ends.is_none();
                    assert!(none, "a refused fade was partly applied");
                    *counts.entry("refused fades").or_default() += 1;
                    continue;
                }
                if begins.is_none() && ends.is_none() && unlisted > 0 {
                    unlisted -= 1;
                    continue;
                }
                let complete = match (ramp.kind, begins, ends) {
                    (Kind::Cross, Some(a), Some(b)) => a.0 != b.0,
                    (Kind::Out, _, Some(_)) | (Kind::In, Some(_), _) => true,
                    _ => false,
                };
                assert!(complete, "a fade is missing without a report");
                for (edge, clip) in [begins, ends].iter().enumerate() {
                    if let Some((n, _)) = clip {
                        sides[*n].explained[edge] = true;
                        sides[*n].crossed[edge] |= ramp.kind == Kind::Cross;
                    }
                }
                *counts.entry("fades").or_default() += 1;
            }
            let halves = crossed.values().all(|spots| spots.len() <= 1);
            assert!(halves, "crossfade halves cover different samples");
            for ((c, edit), sides) in native.iter().zip(&edits).zip(&sides) {
                if let Some(f) = c.get("fades").filter(|f| !f.is_null()) {
                    let end = whole(&c["offset"]) + whole(&c["frames"]);
                    assert_eq!(f["first"], c["offset"], "envelope off its clip");
                    assert_eq!(whole(&f["end"]), end, "envelope off its clip");
                    for (known, edge) in sides.explained.iter().zip(["fade_in", "fade_out"]) {
                        let none = f[edge].as_u64().unwrap_or(0) == 0;
                        assert!(*known || none, "unexplained fade");
                    }
                }
                // Only a crossfade may move an edge.
                for (moved, crossed) in edit.iter().zip(sides.crossed) {
                    assert!(crossed || *moved == 0, "unexplained clip edge");
                }
            }
        }
        *counts.entry("audio tracks").or_default() += 1;
    }
    assert!(tracks.next().is_none(), "an extra track");
    assert!(refused.is_empty() && unlisted == 0, "a refusal has no fade");
    let files = media.values().collect::<BTreeSet<_>>();
    assert_eq!(files.len(), media.len(), "two recordings became one");
    let names = s.recordings();
    let mut known = HashMap::<String, Vec<PathBuf>>::new();
    if !media.is_empty() {
        gather(recordings, &mut known);
    }
    for (index, file) in media {
        let copy = fs::read(project.join(file)).unwrap();
        let name = &names[index];
        let all = &known[&name.to_lowercase()];
        let exact = |p: &&PathBuf| p.file_name().is_some_and(|n| n == name.as_str());
        let found = match (all.iter().find(exact), &all[..]) {
            (Some(p), _) => p,
            (None, [p]) => p,
            _ => panic!("several recordings could be {name}"),
        };
        assert!(fs::read(found).unwrap() == copy, "a recording differs");
        *counts.entry("recordings").or_default() += 1;
    }
}
/// Recordings of the folder and of the one the session keeps beside it.
fn gather(folder: &Path, out: &mut HashMap<String, Vec<PathBuf>>) {
    for place in [folder.to_owned(), folder.join("Audio Files")] {
        for entry in fs::read_dir(place).into_iter().flatten() {
            let entry = entry.unwrap();
            // The entry itself, not what a link points to.
            if entry.file_type().unwrap().is_file() {
                let name = entry.file_name().to_string_lossy().to_lowercase();
                out.entry(name).or_default().push(entry.path());
            }
        }
    }
}
/// The clip that fades in and the one that fades out as this ramp asks, each
/// with the sample where its fade begins.
fn carried(native: &[Value], edits: &[[i64; 2]], ramp: &Ramp) -> [Option<(usize, i64)>; 2] {
    let start = |n: usize| whole(&native[n]["start"]);
    let stop = |n: usize| start(n) + whole(&native[n]["frames"]);
    // Edges as placed, before any crossfade moved them.
    let all = 0..native.len();
    let starts = all
        .clone()
        .map(|n| start(n) + edits[n][0])
        .collect::<Vec<_>>();
    let stops = all.map(|n| stop(n) - edits[n][1]).collect::<Vec<_>>();
    let fits = |n: usize, edge: &str, begin: i64| {
        let off = begin + ramp.before - ramp.at;
        let close = if ramp.kind == Kind::Cross { 0 } else { 2 };
        (native[n]["fades"][edge] == ramp.length && off.abs() <= close).then_some((n, begin))
    };
    let begins = nearest(&starts, ramp.at).filter(|_| ramp.kind != Kind::Out);
    let ends = nearest(&stops, ramp.at).filter(|_| ramp.kind != Kind::In);
    [
        begins.and_then(|n| fits(n, "fade_in", start(n))),
        ends.and_then(|n| fits(n, "fade_out", stop(n) - ramp.length)),
    ]
}

/// The first MIDI track carries the tempo map and the others stay without one.
fn conductor(s: &Source, track: &Value, first: bool) {
    let midi = &track["midi"];
    let [ppq, quarter] = [whole(&midi["ppq"]), QUARTER as i64];
    let mut got = Vec::new();
    for e in list(midi, "events") {
        let data = list(e, "data").iter().map(whole).collect::<Vec<_>>();
        let known = match (whole(&e["status"]), e["meta"].as_i64()) {
            (0xff, Some(0x51)) => {
                got.push((whole(&e["tick"]), data.iter().fold(0, |n, b| n << 8 | b)));
                data.len() == 3
            }
            (0xff, Some(3)) => {
                let name = data.iter().map(|&b| b as u8).collect::<Vec<_>>();
                whole(&e["tick"]) == 0 && track["name"].as_str().unwrap().as_bytes() == name
            }
            (0xff, Some(0x2f)) => data.is_empty(),
            (status, None) => matches!(status & 0xf0, 0x80 | 0x90 | 0xb0),
            _ => false,
        };
        assert!(known, "a stray MIDI event");
    }
    let want = if first { &s.tempo[..] } else { &[] };
    assert_eq!(want.len(), got.len(), "tempo count");
    for (w, g) in want.iter().zip(got) {
        let off: i64 = 2 * (w.0 * ppq - g.0 * quarter);
        assert!(off.abs() <= quarter, "tempo place");
        assert_eq!((w.2 * 1e6).round() as i64, g.1, "tempo");
    }
}

pub fn notes(s: &Source, doc: &Value, report: &Value, counts: &mut Counts) {
    let lists = s.rows(0x1058, 0x1057);
    let mut tracks = list(doc, "tracks")
        .iter()
        .filter(|t| t.get("midi").is_some());
    let on = |e: &Value| whole(&e["status"]) & 0xf0 == 0x90;
    if lists.is_empty() {
        // A session without instruments may still need a track for its tempo.
        let plain = s.tempo.iter().all(|t| (t.2 - 0.5).abs() < 1e-9);
        let track = tracks.next();
        assert!(track.is_some() || plain, "the tempo map is missing");
        if let Some(t) = track {
            assert_eq!(t["name"], "Tempo");
            conductor(s, t, true);
            assert!(!list(&t["midi"], "events").iter().any(on));
        }
        assert!(tracks.next().is_none(), "an extra MIDI track");
        return;
    }
    let chunks = s.notes();
    let controls = s.controls();
    let clips = s.rows(0x2634, 0x2633);
    let clips = clips.into_iter().map(|r| s.clip(r)).collect::<Vec<_>>();
    let [mut slivers, mut lengthened, mut dropped] = [0; 3];
    for (n, span) in lists.iter().enumerate() {
        let track = tracks.next().expect("a MIDI track is missing");
        conductor(s, track, n == 0);
        assert_eq!(track["name"], s.text(span.0).0);
        let ppq = whole(&track["midi"]["ppq"]);
        let quarter = QUARTER as i64;
        let tick = |at: i64| (2 * at * ppq + quarter).div_euclid(2 * quarter);
        let near = |at: i64, got: i64| (2 * (at * ppq - got * quarter)).abs() <= quarter;
        let (mut want, mut moves) = (Vec::new(), Vec::new());
        for row in s.kids(*span, 0x1056) {
            let core = s.kids(row, 0x104f)[0];
            let clip = &clips[s.u32(core.0 + 2) as usize];
            let at = (s.u64(core.0 + 7) & !MUSICAL) as i64 - ORIGIN;
            for &(start, number, value) in &controls[clip.media] {
                let inside = start - (clip.offset - ORIGIN);
                if (0..clip.length).contains(&inside) && at + inside >= 0 {
                    moves.push((tick(at + inside), number, value));
                }
            }
            for &(start, length, key, velocity) in &chunks[clip.media] {
                let inside = start - (clip.offset - ORIGIN);
                if !(0..clip.length).contains(&inside) {
                    continue;
                }
                let begin = at + inside;
                let stop = at + clip.length;
                if begin < 0 || velocity == 0 || length == 0 {
                    dropped += 1;
                } else if tick(begin) == tick(stop) {
                    // Under one tick remains at the edge of the clip.
                    slivers += 1;
                } else {
                    want.push((key, velocity, begin, (begin + length).min(stop)));
                }
            }
        }
        let mut held = HashMap::<(i64, i64), Vec<(i64, i64)>>::new();
        let (mut got, mut set) = (Vec::new(), Vec::new());
        for e in list(&track["midi"], "events") {
            let status = whole(&e["status"]);
            let data = list(e, "data").iter().map(whole).collect::<Vec<_>>();
            let at = whole(&e["tick"]);
            match status & 0xf0 {
                0x90 => held
                    .entry((status & 15, data[0]))
                    .or_default()
                    .push((at, data[1])),
                0x80 => {
                    let (from, velocity) = held.get_mut(&(status & 15, data[0])).unwrap().remove(0);
                    got.push((data[0] as u8, velocity as u8, from, at));
                }
                0xb0 if status == 0xb0 => set.push((at, data[0], data[1])),
                _ => {}
            }
        }
        moves.sort_unstable();
        set.sort_unstable();
        assert_eq!(moves, set, "controllers");
        assert!(held.values().all(Vec::is_empty), "a note hangs");
        assert_eq!(want.len(), got.len(), "note count");
        want.sort_unstable();
        got.sort_unstable();
        for (a, b) in want.iter().zip(&got) {
            assert_eq!((a.0, a.1), (b.0, b.1), "note");
            assert!(near(a.2, b.2), "note start");
            if tick(a.2) == tick(a.3) {
                lengthened += 1;
                assert_eq!(b.3, b.2 + 1, "short note");
            } else {
                assert!(near(a.3, b.3), "note length");
            }
        }
        *counts.entry("notes").or_default() += got.len();
        *counts.entry("MIDI tracks").or_default() += 1;
    }
    assert!(tracks.next().is_none(), "an extra MIDI track");
    assert_eq!(dropped, total(report, "omitted_notes"));
    assert_eq!(slivers, total(report, "clip_edge_slivers"));
    assert_eq!(lengthened, total(report, "lengthened_notes"));
}

pub fn markers(s: &Source, doc: &Value, counts: &mut Counts) {
    let rows = s.rows(0x2030, 0x2077).into_iter();
    let mut want = rows
        .filter(|&(a, _)| s.d[a + 3] == 9)
        .map(|(a, _)| {
            let (name, at) = s.text(a + 6);
            (i64::from(s.u16(a)), name, s.frame(s.u64(at)))
        })
        .collect::<Vec<_>>();
    let mut got = list(doc, "locations")
        .iter()
        .map(|m| {
            let name = m["name"].as_str().unwrap().to_owned();
            (whole(&m["number"]), name, whole(&m["start"]))
        })
        .collect::<Vec<_>>();
    want.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
    got.sort();
    assert_eq!(want.len(), got.len(), "marker count");
    for (a, b) in want.iter().zip(&got) {
        assert_eq!((a.0, &a.1), (b.0, &b.1));
        assert!(rounds_to(a.2, b.2), "marker position");
    }
    counts.insert("markers", got.len());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ptx::tests::check::source::MUSICAL;

    #[test]
    fn fades_at_half_samples_find_the_clip_the_importer_finds() {
        let s = Source {
            d: vec![],
            top: vec![],
            rate: 48_000,
            tempo: vec![(0, 0., 0.5)],
        };
        let at = |tick: i64| {
            let raw = MUSICAL | (ORIGIN + tick) as u64;
            s.frame(raw).max(0.).round() as i64
        };
        // Exactly 1000.5 rounds up, to the second of two adjacent clips.
        assert_eq!(at(40_020), 1001);
        assert_eq!(nearest(&[1000, 1001], at(40_020)), Some(1));
        // Exactly 1501.5 on paper, just below it in double precision.
        assert_eq!(at(60_060), 1501);
        assert_eq!(nearest(&[1501, 1502], at(60_060)), Some(0));
        assert_eq!(at(-5), 0);
        assert_eq!(nearest(&[10, 20], 15), None);
    }
}
