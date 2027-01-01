//! Compares a converted project with a separate reading of its source. Nothing
//! here may use the importer's decoder, or a mistake could hide in both.
mod edits;
mod index;
mod mixer;
pub mod order;
mod source;
pub use source::{Span, blocks};

use serde_json::Value;
use source::Source;
use std::{collections::BTreeMap, fs, path::Path};

/// How much was compared, so an empty check cannot pass for a full one.
pub type Counts = BTreeMap<&'static str, usize>;

/// `project` holds the converted session and `audio` the original recordings.
#[track_caller]
pub fn matches(raw: &[u8], project: &Path, audio: &Path) -> Counts {
    compare(raw, project, audio, false)
}
/// The same for a session whose mixer is meant to be refused.
#[track_caller]
pub fn matches_without_mixer(raw: &[u8], project: &Path, audio: &Path) -> Counts {
    compare(raw, project, audio, true)
}
/// Every document the tests write comes through here. `old` is what was written
/// before the index was kept up to date.
pub fn written(mut old: Vec<u8>, new: &[u8], pointer: Option<u32>) {
    index::follow(new).unwrap();
    old[27..31].copy_from_slice(&pointer.unwrap().to_le_bytes());
    assert!(old == new || index::follow(&old).is_err());
}
/// Whether the index of a written file leads to its blocks.
pub fn indexed(raw: &[u8]) -> Result<usize, String> {
    index::follow(&Source::new(raw).d)
}
/// How many clip gains the separate reading finds.
pub fn gains(raw: &[u8]) -> Result<usize, &'static str> {
    Source::new(raw).gains().map(|rows| rows.len())
}
/// Start, number, name and recording of the clips of every channel, track by track.
pub type Shown = Vec<Vec<Vec<(i64, usize, String, String)>>>;
pub fn shown(raw: &[u8]) -> Shown {
    let s = Source::new(raw);
    let files = s.recordings();
    let clips = s.rows(0x262a, 0x2629);
    let lists = s.rows(0x1054, 0x1052);
    let lane = |list: usize| {
        let rows = s.kids(lists[list], 0x1050).into_iter();
        let clip = |row| {
            let core = s.kids(row, 0x104f)[0];
            let item = s.u32(core.0 + 2) as usize;
            let clip = (s.d[core.1] != 1).then(|| s.clip(clips[item]))?;
            let name = s.text(s.kids(clips[item], 0x2628)[0].0).0;
            let file = files[clip.media].clone();
            // A musical place and one in samples can be the same.
            let start = s.frame(s.u64(core.0 + 7)).max(0.).round() as i64;
            (clip.length > 0).then_some((start, item, name, file))
        };
        rows.filter_map(clip).collect::<Vec<_>>()
    };
    let track = |(a, _): Span| {
        let (_, at) = s.text(a);
        let sides = 0..s.u32(at + 1) as usize;
        sides
            .map(|n| lane(usize::from(s.u16(at + 5 + 2 * n))))
            .collect()
    };
    s.rows(0x1015, 0x1014).into_iter().map(track).collect()
}
#[track_caller]
fn compare(raw: &[u8], project: &Path, audio: &Path, refused: bool) -> Counts {
    let read = |name: &str| -> Value {
        serde_json::from_slice(&fs::read(project.join(name)).unwrap()).unwrap()
    };
    let (mut doc, report) = (read("Session.brotools"), read("Import.json"));
    assert_eq!(fs::read(project.join("Source.ptx")).unwrap(), raw);
    let source = Source::new(raw);
    index::follow(&source.d).unwrap();
    assert_eq!(doc["sample_rate"], source.rate);
    // Folders without audio hold nothing of what is compared here.
    let basic = |t: &Value| t["props"]["folder"].is_object() && t["routing"]["auxiliary"] != true;
    let tracks = doc["tracks"].as_array_mut().unwrap();
    let all = tracks.len();
    tracks.retain(|t| !basic(t));
    if let Some(strips) = source.top(0x2624).filter(|_| tracks.len() < all) {
        let folders = source.kids(strips, 0x263b).len();
        assert_eq!(all - tracks.len(), folders, "folders");
    }
    let mut counts = Counts::new();
    edits::audio(&source, &doc, &report, project, audio, &mut counts);
    edits::notes(&source, &doc, &report, &mut counts);
    edits::markers(&source, &doc, &mut counts);
    if refused {
        let mut told = list(&report, "warnings").iter();
        assert!(told.any(|w| w.get("mixer_not_applied").is_some()));
    } else {
        mixer::levels(&source, &doc, &report, &mut counts);
    }
    counts
}

fn list<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v[key].as_array().map_or(&[], Vec::as_slice)
}
fn whole(v: &Value) -> i64 {
    v.as_i64()
        .unwrap_or_else(|| panic!("{v} is no whole number"))
}
/// Edits of one kind, including any the report counts without listing.
fn total(report: &Value, key: &str) -> usize {
    let count = |w: &Value| {
        let rest = if w["unlisted"] == key {
            &w["affected"]
        } else {
            &Value::Null
        };
        w[key].as_u64().unwrap_or(0) + rest.as_u64().unwrap_or(0)
    };
    list(report, "warnings").iter().map(count).sum::<u64>() as usize
}
fn auxiliary(track: &Value) -> bool {
    track["routing"]["auxiliary"] == true || track["routing"]["master"].is_object()
}
