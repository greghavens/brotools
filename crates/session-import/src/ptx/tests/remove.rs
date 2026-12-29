//! Tracks taken out of a session.
use super::super::mixer::Kind;
use super::index::Song;
use super::order::{folder, group, indexed, instruments, names, put, tables};
use super::*;

/// Deletes tracks the way the app does, once nothing plays into them.
fn delete(now: &mut Session, gone: &[&str]) {
    let own = |n: &str| gone.contains(&n.trim_end_matches(" inserts"));
    for track in &mut now.tracks {
        if track.routing.output.as_deref().is_some_and(own) {
            track.routing.output = None;
        }
        track.routing.sends.retain(|s| !own(&s.bus));
    }
    let tracks = now.tracks.iter().enumerate().filter(|t| own(&t.1.name));
    let tracks = tracks.map(|t| t.0).collect();
    now.delete_tracks(&tracks, false).unwrap();
}
fn find(blocks: &mut [Vec<u8>], kind: u16) -> &mut Vec<u8> {
    let mut all = blocks.iter_mut();
    all.find(|b| b[7..9] == kind.to_le_bytes()).unwrap()
}
fn with_groups(folders: &[Vec<u8>], groups: &[Vec<u8>]) -> Vec<u8> {
    let mut blocks = tables(folders);
    let half = [&(groups.len() as u32).to_le_bytes()[..], &groups.concat()].concat();
    *find(&mut blocks, 0x202b) = block(0x202b, 1, &[&half[..], &half, &[0, 0]].concat());
    document(&blocks, 0xc5)
}

#[test]
fn any_track_can_go() {
    let raw = document(&tables(&[]), 0xc5);
    let sets: [(&[&str], &[&str]); 7] = [
        (&["Hall"], &["Hall"]),
        (&["Mono"], &["Mono"]),
        (&["Wide"], &["Wide"]),
        (&["Room"], &["Room"]),
        (&["Master Fader"], &["Master"]),
        (&["Mono", "Wide"], &["Mono", "Wide"]),
        (
            &["Hall", "Wide", "Master Fader"],
            &["Hall", "Wide", "Master"],
        ),
    ];
    for (gone, listed) in sets {
        let song = Song::new(&raw);
        let (mut now, mut original) = song.open();
        let first = now.clone();
        delete(&mut now, gone);
        let out = original.rewrite(&now).unwrap();
        assert_eq!(out.missing, Vec::<String>::new(), "{gone:?}");
        assert_eq!(check::order::shortened(&raw, &out.bytes), listed);
        assert!(indexed(&out.bytes) == out.bytes, "{gone:?}");
        assert!(out.reopened == now);
        let again = Song::new(&out.bytes);
        assert_eq!(names(&again.open().0), names(&now));
        // Every save starts from the first file, so they can all come back.
        original.replace(out).unwrap();
        let out = original.rewrite(&first).unwrap();
        assert!(out.bytes == raw && out.missing.is_empty());
    }
}
#[test]
fn a_stereo_track_goes_with_all_that_shows_it() {
    let mut blocks = tables(&[]);
    // Its sides differ, so that they are tracks of their own next to it.
    let side = |n, beat| At(n, MUSICAL | (ORIGIN + beat * BEAT), PLAIN);
    let lists = [
        ("Mono", At(0, 0, PLAIN)),
        ("Wide", side(2, 2)),
        ("Wide", side(3, 3)),
    ];
    let lists = lists.map(|(name, at)| playlist(0x1052, 0x1050, name, &[at]));
    *find(&mut blocks, 0x1054) = list(0x1054, &lists);
    let raw = document(&blocks, 0xc5);
    for (gone, listed, missing) in [
        (&["Wide · L"][..], &[][..], &["Wide · L: removed track"][..]),
        (&["Wide · R"], &[], &["Wide · R: removed track"]),
        (
            &["Wide · L", "Wide · R"],
            &[],
            &["Wide · L: removed track", "Wide · R: removed track"],
        ),
        // Nothing leads the sides into it any more.
        (
            &["Wide"],
            &[],
            &[
                "Wide · L: output and sends",
                "Wide · R: output and sends",
                "Wide: removed track",
            ],
        ),
        (&["Wide", "Wide · L", "Wide · R"], &["Wide"], &[]),
    ] {
        let song = Song::new(&raw);
        let (mut now, original) = song.open();
        let before = now.tracks.len();
        delete(&mut now, gone);
        assert_eq!(now.tracks.len(), before - gone.len());
        let out = original.rewrite(&now).unwrap();
        assert_eq!(out.missing, missing);
        assert_eq!(check::order::shortened(&raw, &out.bytes), listed);
    }
}
#[test]
fn a_shared_playlist_stays_with_the_other_track() {
    let mut blocks = tables(&[]);
    let audio = [track("Mono", &[1, 2]), track("Wide", &[1, 2])];
    *find(&mut blocks, 0x1015) = list(0x1015, &audio);
    let raw = document(&blocks, 0xc5);
    for gone in ["Mono", "Wide"] {
        let song = Song::new(&raw);
        let (mut now, original) = song.open();
        delete(&mut now, &[gone]);
        let out = original.rewrite(&now).unwrap();
        assert_eq!(out.missing, Vec::<String>::new());
        assert_eq!(check::order::shortened(&raw, &out.bytes), [gone]);
        assert!(indexed(&out.bytes) == out.bytes);
    }
}
#[test]
fn tracks_go_with_other_edits() {
    let raw = document(&tables(&[]), 0xc5);
    let song = Song::new(&raw);
    let (mut now, original) = song.open();
    delete(&mut now, &["Hall", "Mono"]);
    put(&mut now, &["Keys", "Wide", "Room", "Master Fader"]);
    let wide = now.tracks.iter_mut().find(|t| t.name == "Wide").unwrap();
    wide.gain = 0.5;
    wide.name = "Something longer".into();
    wide.clips.iter_mut().for_each(|c| c.start += 48_000);
    let out = original.rewrite(&now).unwrap();
    assert_eq!(out.missing, Vec::<String>::new());
    assert!(out.reopened == now);
    let shown = Song::new(&out.bytes).open().0;
    let left = ["Keys", "Something longer", "Room", "Master Fader"];
    assert_eq!(names(&shown)[..4], left);
}
#[test]
fn a_lost_edit_does_not_bring_tracks_back() {
    let raw = document(&tables(&[]), 0xc5);
    let song = Song::new(&raw);
    let (mut now, mut original) = song.open();
    now.tracks[0].gain = 0.5;
    let out = original.rewrite(&now).unwrap();
    original.replace(out).unwrap();
    delete(&mut now, &["Mono"]);
    // No fader goes this far, so this save has to fall back.
    let hall = now.tracks.iter_mut().find(|t| t.name == "Hall").unwrap();
    hall.gain = 100.;
    let out = original.rewrite(&now).unwrap();
    assert_eq!(out.missing, ["Hall: fader"]);
    let shown = Song::new(&out.bytes).open().0;
    assert!(shown.tracks.iter().all(|t| t.name != "Mono"));
    let hall = shown.tracks.iter().find(|t| t.name == "Hall").unwrap();
    assert!((hall.gain - 0.5).abs() < 0.01);
}
#[test]
fn a_track_that_has_to_stay_keeps_no_other() {
    // Room would leave its group empty.
    let all = [group("All", &[0, 1, 2, 3, 4, 5]), group("One", &[3])];
    let raw = with_groups(&[], &all);
    let song = Song::new(&raw);
    let (mut now, original) = song.open();
    delete(&mut now, &["Room", "Hall", "Wide"]);
    let out = original.rewrite(&now).unwrap();
    assert_eq!(out.missing, ["Room: removed track"]);
    assert_eq!(check::order::shortened(&raw, &out.bytes), ["Hall", "Wide"]);
}
#[test]
fn folders_go_with_their_tracks() {
    // Hall holds Mono and Wide, and Room holds Keys.
    let raw = document(&tables(&[folder(1, &[2, 3]), folder(4, &[5])]), 0xc5);
    let cases: [(&[&str], &[&str], &[&str]); 4] = [
        (&["Mono"], &["Mono"], &[]),
        (&["Hall", "Mono", "Wide"], &["Hall", "Mono", "Wide"], &[]),
        // The folder would be empty, or its tracks in none.
        (&["Mono", "Wide"], &["Mono"], &["Wide"]),
        (&["Hall"], &[], &["Hall"]),
    ];
    for (gone, listed, stay) in cases {
        let song = Song::new(&raw);
        let (mut now, original) = song.open();
        delete(&mut now, gone);
        let out = original.rewrite(&now).unwrap();
        assert_eq!(check::order::shortened(&raw, &out.bytes), listed);
        let named =
            |l: &String| stay.iter().any(|s| l.starts_with(s)) && l.ends_with(": removed track");
        assert_eq!(out.missing.is_empty(), stay.is_empty());
        assert!(out.missing.iter().all(named), "{:?}", out.missing);
    }
}
#[test]
fn the_instrument_with_the_tempo_stays() {
    let raw = document(&instruments(2), 0xc5);
    let song = Song::new(&raw);
    let (mut now, original) = song.open();
    delete(&mut now, &["Bass"]);
    let out = original.rewrite(&now).unwrap();
    assert_eq!(out.missing, Vec::<String>::new());
    assert_eq!(check::order::shortened(&raw, &out.bytes), ["Bass"]);
    let (mut now, _) = song.open();
    now.tracks.retain(|t| t.name != "Keys");
    let out = original.rewrite(&now).unwrap();
    assert_eq!(out.missing, ["Keys: removed track"]);
    assert!(out.bytes == raw);
}

/// Deletes every third audio track and instrument of a real session, and then
/// every third auxiliary.
pub(super) fn survives_saving(song: &Path, audio: &Path, raw: &[u8]) {
    let project = song.with_extension("brotools");
    for (what, kinds) in [
        ("sources", [Kind::Audio, Kind::Instrument]),
        ("buses", [Kind::Auxiliary; 2]),
    ] {
        let (now, names) = thinned(audio, raw, &project, &kinds);
        let (bytes, lost) = saved(raw, audio, &project, &now);
        let gone = check::order::shortened(raw, &bytes);
        let stay = |l: &&String| l.ends_with(": removed track");
        let stay = lost.iter().filter(stay).count();
        println!(
            "{what}: {} of {} deleted, {} lost",
            gone.len(),
            names.len(),
            lost.len()
        );
        let mut kinds = std::collections::BTreeMap::new();
        for line in &lost {
            let kind = line.rsplit_once(": ").map_or(line.as_str(), |l| l.1);
            *kinds.entry(kind).or_insert(0) += 1;
        }
        println!("  lost: {kinds:?}");
        assert!(gone.iter().all(|n| names.contains(n)));
        assert!(gone.len() == names.len() || stay > 0);
        assert!(names.is_empty() || !gone.is_empty());
        for line in &lost {
            let known = [": removed track", ": output and sends"];
            let known = known.iter().any(|k| line.ends_with(k));
            assert!(known || line == "Track order", "{line}");
        }
        let out = tempfile::tempdir().unwrap();
        let again = out.path().join("Again.ptx");
        fs::write(&again, &bytes).unwrap();
        let folder = out.path().join("New");
        convert(&again, audio, &folder).unwrap();
        check::matches(&bytes, &folder, audio);
    }
}
fn thinned(audio: &Path, raw: &[u8], project: &Path, kinds: &[Kind]) -> (Session, Vec<String>) {
    let doc = Document::decode(raw).unwrap();
    let strips = &doc.mixer.as_ref().unwrap().as_ref().unwrap().strips;
    let place = super::super::Place::Keep(project);
    let opened = super::super::assemble(&doc, audio, true, place).unwrap();
    let mut now = opened.session;
    now.bind_media(project).unwrap();
    let first = strips.iter().position(|s| s.kind == Kind::Instrument);
    let own = (0..strips.len()).filter(|n| kinds.contains(&strips[*n].kind));
    let own = own.filter(|n| Some(*n) != first);
    let gone = own.skip(1).step_by(3).collect::<Vec<_>>();
    // Sides go with their track.
    let mut names = std::collections::BTreeSet::new();
    let mut last = (false, String::new());
    now.tracks.retain(|t| {
        if let Some(home) = opened.homes.iter().find(|h| t.origin == Some(h.origin)) {
            last = (gone.contains(&home.strip), t.name.trim_start().into());
        }
        let own = t.name.trim_start().strip_prefix(&last.1);
        let own = own.is_some_and(|o| ["", " · L", " · R"].contains(&o));
        let goes = last.0 && own && t.origin.is_some();
        if goes {
            names.insert(t.name.clone());
        }
        !goes
    });
    for track in &mut now.tracks {
        let routing = &mut track.routing;
        routing.sends.retain(|s| !names.contains(&s.bus));
        routing.output = routing.output.take().filter(|n| !names.contains(n));
        for insert in &mut track.inserts {
            insert.key = insert.key.take().filter(|n| !names.contains(n));
        }
    }
    (now, gone.iter().map(|n| strips[*n].name.clone()).collect())
}
