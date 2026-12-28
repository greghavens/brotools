//! Compares a converted project with a separate reading of its source. Nothing
//! here may use the importer's decoder, or a mistake could hide in both.
mod edits;
mod mixer;
mod source;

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
#[track_caller]
fn compare(raw: &[u8], project: &Path, audio: &Path, refused: bool) -> Counts {
    let read = |name: &str| -> Value {
        serde_json::from_slice(&fs::read(project.join(name)).unwrap()).unwrap()
    };
    let (doc, report) = (read("Session.brotools"), read("Import.json"));
    assert_eq!(fs::read(project.join("Source.ptx")).unwrap(), raw);
    let source = Source::new(raw);
    assert_eq!(doc["sample_rate"], source.rate);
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
    track["routing"]["auxiliary"] == true
}
