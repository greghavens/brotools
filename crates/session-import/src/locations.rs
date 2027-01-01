//! LOCATION is the exported position. TIME REFERENCE may independently use ticks.
use super::label;
use brotools_engine::Location;
use std::collections::BTreeSet;

pub(super) fn heading(value: &str) -> bool {
    matches!(
        value.replace(' ', "").as_str(),
        "MARKERSLISTING" | "MARKERLISTING" | "MARKERLIST" | "MARKERSLIST"
    )
}

pub(super) fn parse(text: &str) -> (Vec<Location>, Vec<String>) {
    parse_positions(text, |raw| raw.parse().ok())
}

pub(super) fn parse_positions(
    text: &str,
    position: impl Fn(&str) -> Option<u64>,
) -> (Vec<Location>, Vec<String>) {
    let mut found = Vec::new();
    let mut warnings = Vec::new();
    let mut numbers = BTreeSet::new();
    let mut columns = Vec::<String>::new();
    let mut reading = false;
    for (i, line) in text.trim_start_matches('\u{feff}').lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let fields = line.split('\t').map(str::trim).collect::<Vec<_>>();
        let key = label(fields[0]);
        if fields[1..].iter().all(|s| s.is_empty()) {
            if heading(&key) {
                reading = true;
                columns.clear();
                continue;
            }
            if key.replace(' ', "").ends_with("LISTING") || key.ends_with(" LIST") {
                reading = false;
            }
        }
        if !reading {
            continue;
        }
        if matches!(
            key.as_str(),
            "TRACK NAME"
                | "SESSION NAME"
                | "SAMPLE RATE"
                | "# OF AUDIO TRACKS"
                | "TIME FORMAT"
                | "TIMECODE FORMAT"
                | "SESSION START TIMECODE"
        ) {
            reading = false;
            continue;
        }
        if fields.iter().any(|s| label(s) == "LOCATION")
            && fields.iter().any(|s| label(s) == "NAME")
        {
            columns = fields.iter().map(|s| label(s)).collect();
            continue;
        }
        let get = |name: &str| {
            columns
                .iter()
                .position(|c| c == name)
                .and_then(|n| fields.get(n))
                .copied()
        };
        let row = || -> Option<Location> {
            let number = get("#")?.parse::<u32>().ok()?;
            let start = position(get("LOCATION")?)?;
            let name = get("NAME")?;
            if name.is_empty() || number == 0 {
                return None;
            }
            Some(Location {
                number,
                start,
                name: name.into(),
                end: None,
                comments: get("COMMENTS").unwrap_or_default().into(),
                general: Default::default(),
            })
        };
        if let Some(loc) = row()
            && numbers.insert(loc.number)
        {
            found.push(loc);
        } else {
            warnings.push(format!("line {}: marker retained in source only. Need unique #, exact LOCATION in the export time scale and NAME",i+1));
        }
    }
    (found, warnings)
}
