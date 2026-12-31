//! Unsafe code stays in the helper process.
use std::collections::{BTreeMap, BTreeSet};

/// Goes by Cargo.lock, which has the crates of every system, fetched or not.
#[test]
fn neither_the_app_nor_the_engine_can_reach_this_crate() {
    let lock = include_str!("../../../Cargo.lock");
    let quoted = |line: &str| line.split('"').nth(1).map(str::to_owned);
    let mut needs = BTreeMap::<String, BTreeSet<String>>::new();
    for part in lock.split("[[package]]").skip(1) {
        let name = part.lines().find(|l| l.starts_with("name = "));
        let name = name.and_then(quoted).unwrap();
        // Some have their version behind the name.
        let own = part.lines().filter(|l| l.starts_with(" \""));
        let own = own.filter_map(quoted);
        let own = own.map(|n| n.split(' ').next().unwrap().to_owned());
        needs.entry(name).or_default().extend(own);
    }
    for package in ["brotools", "brotools-engine", "brotools-hosting"] {
        let mut seen = BTreeSet::new();
        let mut next = vec![package];
        while let Some(name) = next.pop() {
            if seen.insert(name) {
                next.extend(needs[name].iter().map(String::as_str));
            }
        }
        assert!(seen.len() > 1);
        for never in ["brotools-plugin-native", "clack-host", "clap-sys"] {
            assert!(!seen.contains(never), "{package} reaches {never}");
        }
    }
}
