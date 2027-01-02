use super::super::tools::tests::{Window, near};
use super::*;
use brotools_engine::{Pan, Side, Take, Track};
use egui::{Event, Modifiers, PointerButton, Pos2};

#[test]
fn batch_preset_menus_replace_and_recall_across_both_dialogs() -> Result<()> {
    let mut w = Window::new()?;
    let dir = tempfile::tempdir()?;
    w.studio.preferences.file = Some(dir.path().join("preferences.json"));
    w.studio.keep_rename(0, (Default::default(), None));
    let click = |w: &mut Window, text: &str| {
        w.frame(vec![]);
        let pos = w.word(text).unwrap_or_else(|| panic!("missing {text}"));
        w.hit(pos + egui::vec2(4., 5.), PointerButton::Primary);
    };
    let mut rule = brotools_engine::BatchRename::default();
    rule.replace.with = "New rule".into();
    w.studio.clip_list.dialog = Some(Dialog::Batch(Box::new((rule.clone(), false)), false));
    click(&mut w, "Save Preset");
    click(&mut w, "Replace Preset 1");
    assert_eq!(
        w.studio.preferences.rename[0],
        Some((rule.clone(), Some(false)))
    );
    w.studio.clip_list.dialog = Some(Dialog::Batch(Box::new((Default::default(), true)), false));
    click(&mut w, "Load Preset");
    click(&mut w, "Preset 1");
    let Some(Dialog::Batch(clip, false)) = w.studio.clip_list.dialog.take() else {
        panic!("missing clip dialog")
    };
    assert_eq!(*clip, (rule.clone(), false));
    w.studio.board.dialog = Some(board::Dialog::Batch(Box::default()));
    click(&mut w, "Load Preset");
    click(&mut w, "Preset 1");
    let Some(board::Dialog::Batch(track)) = w.studio.board.dialog.take() else {
        panic!("missing track dialog")
    };
    assert_eq!(*track, rule);
    Ok(())
}
fn doc(w: &Window) -> &Session {
    w.studio.doc.as_ref().unwrap()
}
fn button(pos: Pos2, pressed: bool, modifiers: Modifiers) -> Vec<Event> {
    vec![Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers,
    }]
}
fn key(key: Key) -> Vec<Event> {
    vec![Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    }]
}
fn wide(second: f32, wide: bool) -> Option<Pan> {
    let left = if wide { -1. } else { second };
    Some(Pan {
        left,
        right: wide.then_some(1.),
        center: 0.,
    })
}
/// A window with half a second of a mono and of a stereo sound in the list, named
/// Anna and Bert, and with all of the first in the name of Cleo. The tracks of
/// the session are mono and stereo, both empty.
fn listed() -> Result<Window> {
    let mut w = Window::new()?;
    let home = w.studio.path.parent().unwrap().to_owned();
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: 48_000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut wav = hound::WavWriter::create(home.join("both.wav"), spec)?;
    for n in 0..48_000i32 {
        wav.write_sample(if n % 2 == 0 { 4_000i16 } else { 9_000 })?;
    }
    wav.finalize()?;
    w.studio.rework("", |d, _, _| {
        d.minimum_frames = Some(96_000);
        let mut one = d.tracks[0].clips[0].clone();
        let whole = one.clone();
        one.frames = 24_000;
        for (n, (name, wav)) in [
            ("Anna", "one.wav"),
            ("Bert", "both.wav"),
            ("Cleo", "one.wav"),
        ]
        .into_iter()
        .enumerate()
        {
            let mut clip = if n == 2 { whole.clone() } else { one.clone() };
            (clip.media, clip.sha256) = (wav.into(), None);
            clip.props.name = Some(name.into());
            d.loose.push(clip);
        }
        for (t, stereo) in d.tracks.iter_mut().zip([false, true]) {
            t.clips.clear();
            t.pan = wide(0., stereo);
        }
        Ok([0].into())
    })?;
    // What the emptied tracks had is of no interest.
    w.studio
        .doc
        .as_mut()
        .unwrap()
        .loose
        .retain(|c| c.props.name.is_some());
    w.studio.history = Default::default();
    w.list = true;
    w.studio.selection = None;
    w.frame(vec![]);
    w.frame(vec![]);
    Ok(w)
}
#[test]
fn selected_clips_export_without_touching_existing_files() -> Result<()> {
    let w = listed()?;
    let doc = doc(&w);
    let project = &w.studio.path;
    let folder = tempfile::tempdir()?;
    let dest = folder.path();
    let clips = doc
        .loose
        .iter()
        .take(2)
        .map(Clip::off_track)
        .collect::<Vec<_>>();
    let keep = dest.join("Anna-01.wav");
    std::fs::write(&keep, b"other audio")?;
    let files = doc.export_listed(project, &clips, dest, &Default::default())?;
    assert_eq!(files.len(), 2);
    for (n, file) in files.iter().enumerate() {
        let (spec, frames) = brotools_engine::inspect_wav(file)?;
        assert_eq!(
            (spec.channels, spec.bits_per_sample, frames),
            (n as u16 + 1, 32, 24000)
        );
    }
    let defs = dest.join("Definitions.json");
    definitions_to(project, doc.sample_rate, &clips, &defs)?;
    let json: serde_json::Value = serde_json::from_slice(&std::fs::read(&defs)?)?;
    assert_eq!(
        serde_json::from_value::<Vec<Clip>>(json["clips"].clone())?,
        clips
    );
    assert!(definitions_to(project, doc.sample_rate, &[], &defs).is_err());
    let mut bad = clips;
    bad[1].media = "missing.wav".into();
    assert!(
        doc.export_listed(project, &bad, dest, &Default::default())
            .is_err()
    );
    assert_eq!(std::fs::read_dir(dest)?.count(), 4);
    assert_eq!(std::fs::read(keep)?, b"other audio");
    Ok(())
}
#[test]
fn rating_sort_places_unrated_clips_below_one_star() -> Result<()> {
    let mut w = listed()?;
    w.studio.arrange("Rate clips", |doc| {
        for (n, stars) in [(0, 5), (1, 1)] {
            doc.rate_listed(&[doc.loose[n].row()].into(), Some(stars))?;
        }
        Ok(())
    })?;
    w.studio.clip_list.sort = By::Rating;
    for descending in [false, true] {
        w.studio.clip_list.descending = descending;
        w.studio.sync_list();
        let ratings = w
            .studio
            .clip_list
            .rows
            .iter()
            .map(|r| r.rating)
            .collect::<Vec<_>>();
        let mut expected = [None, Some(1), Some(5)];
        if descending {
            expected.reverse();
        }
        assert_eq!(ratings, expected);
    }
    Ok(())
}
#[test]
fn workspace_guitar_matches_exact_paths_and_only_saved_settings() -> Result<()> {
    let mut w = listed()?;
    w.studio.arrange("Remember amp", |doc| {
        doc.loose[0].props.amp = Some(Default::default());
        doc.loose[1].props.amp = Some(Default::default());
        Ok(())
    })?;
    let home = w.studio.path.parent().unwrap().to_owned();
    w.studio.clip_list.find = "missing".into();
    w.studio.clip_list.hide_parts = true;
    w.studio.show_guitar_clips(vec![home.join("one.wav")]);
    let expected = [doc(&w).loose[0].row()].into();
    assert_eq!(w.studio.listed_rows(), expected);
    assert!(w.studio.show.clips);
    assert_eq!(w.studio.clip_list.sort, By::Amp);
    w.studio
        .show_guitar_clips(vec![home.join("different/both.wav")]);
    assert_eq!(w.studio.listed_rows(), expected);
    assert!(w.studio.status.contains("No Bro Amp"));
    Ok(())
}
#[test]
fn listed_pedal_chains_require_matching_slots() -> Result<()> {
    let mut w = listed()?;
    let mut chain = ["tuner", "drive", "amp", "chorus"].map(brotools_engine::plugins::Insert::new);
    chain[0].params.insert("a440".into(), 442.);
    chain[1].params.insert("drive".into(), 8.);
    chain[2].params.insert("voice".into(), 2.);
    chain[3].bypass = true;
    w.studio.arrange("Build rig", |d| {
        d.tracks[0].inserts = chain.to_vec();
        Ok(())
    })?;
    w.studio.sync_list();
    let row = doc(&w).loose[0].row();
    let rows: BTreeSet<_> = [row.clone()].into();
    w.studio.paste_target = Some(0);
    w.studio.clip_list.chosen = rows.clone();
    w.studio.clip_list_do(Do::StoreRig);
    let mut saved: Session = serde_json::from_slice(&serde_json::to_vec(doc(&w))?)?;
    assert_eq!(saved.loose[0].props.pedals.len(), 3, "{}", w.studio.status);
    saved.tracks[0].inserts.swap(0, 1);
    let before = saved.clone();
    assert!(saved.recall_listed_rig(&row, 0).is_err());
    assert_eq!(saved, before);
    saved.tracks[0].inserts[1]
        .params
        .insert("playing".into(), 1.);
    assert!(saved.store_listed_rig(&rows, 0).is_err());
    saved.store_listed_amp(&rows, None)?;
    assert!(saved.loose[0].props.pedals.is_empty());
    w.studio.arrange("Reset rig", |d| {
        for insert in &mut d.tracks[0].inserts {
            insert.params.clear();
            insert.bypass = false;
        }
        Ok(())
    })?;
    let before = doc(&w).clone();
    w.studio.paste_target = Some(0);
    w.studio.clip_list.chosen = rows;
    w.studio.clip_list_do(Do::RecallRig);
    assert_eq!(doc(&w).tracks[0].inserts, chain, "{}", w.studio.status);
    w.studio.run(Action::Undo(false))?;
    assert_eq!(doc(&w), &before);
    Ok(())
}
#[test]
fn listed_amp_settings_round_trip_and_undo() -> Result<()> {
    let mut w = listed()?;
    let mut amp = brotools_engine::plugins::Insert::new("amp");
    amp.params.insert("voice".into(), 3.);
    amp.params.insert("cabinet".into(), 2.);
    w.studio.arrange("Make amp", |d| {
        d.tracks[0].inserts.push(amp.clone());
        Ok(())
    })?;
    w.studio.paste_target = Some(0);
    w.studio.sync_list();
    let row = doc(&w).loose[0].row();
    let rows: BTreeSet<_> = [row.clone()].into();
    w.studio.clip_list.chosen = rows.clone();
    w.studio.clip_list_do(Do::StoreAmp);
    let mut saved: Session = serde_json::from_slice(&serde_json::to_vec(doc(&w))?)?;
    assert_eq!(
        saved.loose[0].props.amp.as_deref(),
        Some(&amp.params),
        "{}",
        w.studio.status
    );
    w.studio.clip_list.sort = By::Amp;
    w.studio.clip_list.descending = false;
    w.studio.sync_list();
    assert!(
        w.studio
            .clip_list
            .rows
            .last()
            .unwrap()
            .label
            .contains("Bro Amp · Lead")
    );
    w.studio.arrange("Reset amp", |d| {
        d.tracks[0].inserts[0].params.clear();
        Ok(())
    })?;
    w.studio.paste_target = Some(0);
    w.studio.clip_list.chosen = rows.clone();
    w.studio.clip_list_do(Do::RecallAmp);
    assert_eq!(
        doc(&w).tracks[0].inserts[0].params,
        amp.params,
        "{}",
        w.studio.status
    );
    w.studio.run(Action::Undo(false))?;
    assert!(doc(&w).tracks[0].inserts[0].params.is_empty());
    saved.tracks[0].inserts.push(amp);
    assert!(saved.recall_listed_amp(&row, 0).is_err());
    saved.loose[1].props.lock.edit = true;
    let all = saved.clip_list().into_keys().collect();
    assert!(saved.store_listed_amp(&all, None).is_err());
    assert!(saved.loose[0].props.amp.is_some());
    saved.store_listed_amp(&rows, None)?;
    assert!(saved.loose[0].props.amp.is_none());
    for bad in [r#"{"amp":{"voice":4}}"#, r#"{"amp":{"unknown":0}}"#] {
        assert!(serde_json::from_str::<brotools_engine::ClipProps>(bad).is_err());
    }
    Ok(())
}
#[test]
fn listed_ratings_round_trip_and_undo() -> Result<()> {
    let mut w = listed()?;
    let before = doc(&w).clone();
    let rows = [before.loose[0].row()].into();
    w.studio.sync_list();
    w.studio.clip_list.chosen = rows;
    w.studio.clip_list_do(Do::Rate(Some(5)));
    let mut saved: Session = serde_json::from_slice(&serde_json::to_vec(doc(&w))?)?;
    assert_eq!(saved.loose[0].props.rating, Some(5), "{}", w.studio.status);
    let rows = [saved.loose[0].row()].into();
    assert!(saved.rate_listed(&rows, Some(6)).is_err());
    saved.rate_listed(&rows, None)?;
    assert_eq!(saved.loose[0].props.rating, None);
    saved.loose[1].props.lock.edit = true;
    let all = saved.clip_list().into_keys().collect();
    let locked = saved.clone();
    assert!(saved.rate_listed(&all, Some(3)).is_err());
    assert_eq!(saved, locked);
    w.studio.run(Action::Undo(false))?;
    assert_eq!(doc(&w), &before);
    Ok(())
}
#[test]
fn listed_time_stamps_follow_source_trims_and_spot_without_changing_media() -> Result<()> {
    let mut w = listed()?;
    let before = doc(&w).clone();
    let row = before.loose[0].row();
    let rate = before.sample_rate;
    let at = before.timecode.stamp(7200, rate).unwrap();
    w.studio
        .arrange("Time stamp", |doc| doc.stamp_listed(&row, Some(at)))?;
    let saved: Session = serde_json::from_slice(&serde_json::to_vec(doc(&w))?)?;
    assert_eq!(saved.loose[0].user_stamp(rate), Some(at));
    let mut trimmed = saved.loose[0].clone();
    trimmed.start += 1500;
    assert_eq!(trimmed.user_stamp(rate), Some(at));
    trimmed.offset += 1;
    assert_eq!(trimmed.user_stamp(rate), Some(at + 1));
    let mut wrap = saved.clone();
    let day = u64::from(rate) * 86400;
    assert!(wrap.stamp_listed(&row, Some(day)).is_err());
    assert_eq!(wrap, saved);
    wrap.stamp_listed(&row, Some(day - 1))?;
    wrap.loose[0].offset += 1;
    assert_eq!(wrap.loose[0].user_stamp(rate), Some(0));
    w.studio.sync_list();
    w.studio.paste_target = Some(0);
    w.studio.time_listed(&[row].into(), Do::SpotStamp(true))?;
    assert_eq!(doc(&w).tracks[0].clips[0].start, 7200);
    w.studio.run(Action::Undo(false))?;
    w.studio.run(Action::Undo(false))?;
    assert_eq!(doc(&w), &before);
    Ok(())
}
#[test]
fn compact_refresh_refusal_removes_published_media() -> Result<()> {
    let mut w = listed()?;
    let before = doc(&w).clone();
    let mut staged = before.clone();
    let home = w.studio.path.parent().unwrap().to_owned();
    let rows = [staged.loose[0].row()].into();
    let files = staged.compact_listed(&w.studio.path, &rows, &Default::default())?;
    let path = home.join(&staged.loose[0].media);
    assert!(path.exists());
    staged.minimum_frames = Some(brotools_engine::LATEST + 1);
    let revision = w.studio.revision();
    let job = std::thread::spawn(move || Ok((staged, files)));
    w.studio.exporting = Some(super::super::export_ptx::Exporting::Compact(
        revision,
        job,
        "Compacted",
    ));
    let ctx = egui::Context::default();
    let until = Instant::now() + Duration::from_secs(20);
    while w.studio.is_exporting() {
        assert!(Instant::now() < until);
        let _ = ctx.run(Default::default(), |ctx| w.studio.export_window(ctx));
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(w.studio.status.starts_with("Error"), "{}", w.studio.status);
    assert!(!path.exists());
    assert!(home.join("one.wav").exists());
    assert_eq!(w.studio.revision(), revision);
    assert_eq!(doc(&w), &before);
    Ok(())
}
#[test]
fn compact_disposes_of_copies_if_the_session_changed() -> Result<()> {
    let mut w = listed()?;
    let folder = w.studio.path.parent().unwrap().join("Audio Files");
    let row = doc(&w).loose[0].row();
    w.studio.compact_rows([row].into())?;
    w.studio.rework("", |d, _, _| {
        d.minimum_frames = Some(123000);
        Ok(Default::default())
    })?;
    let edited = doc(&w).clone();
    let ctx = egui::Context::default();
    let until = Instant::now() + Duration::from_secs(20);
    while w.studio.is_exporting() {
        assert!(Instant::now() < until);
        let _ = ctx.run(Default::default(), |ctx| w.studio.export_window(ctx));
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(
        w.studio.status.contains("session changed"),
        "{}",
        w.studio.status
    );
    assert_eq!(doc(&w), &edited);
    assert_eq!(std::fs::read_dir(folder)?.count(), 0);
    Ok(())
}
#[test]
fn compact_makes_new_media_and_keeps_the_original_and_undo() -> Result<()> {
    let mut w = listed()?;
    let home = w.studio.path.parent().unwrap().to_owned();
    let original = std::fs::read(home.join("one.wav"))?;
    let mut renamed = doc(&w).clone();
    let row = renamed.loose[0].row();
    let second = renamed.loose[1].row();
    let folder = home.join("Audio Files");
    std::fs::create_dir_all(&folder)?;
    let existing = folder.join("Existing.wav");
    std::fs::write(&existing, b"retain")?;
    let reserved = Default::default();
    let named = [(row.clone(), "New".into()), (second, "Existing".into())].into();
    assert!(
        renamed
            .name_recordings(&w.studio.path, &named, &reserved)
            .is_err()
    );
    assert_eq!(&renamed, doc(&w));
    assert!(!folder.join("New.wav").exists());
    assert_eq!(std::fs::read(&existing)?, b"retain");
    std::fs::remove_file(existing)?;
    let named = [(row, "New".into())].into();
    let mut invalid = renamed.clone();
    invalid.loose[0].media = "invalid.wav".into();
    let invalid_row = invalid.loose[0].row();
    let bad = [(invalid_row, "Bad".into())].into();
    std::fs::write(home.join("invalid.wav"), b"invalid")?;
    assert!(
        invalid
            .name_recordings(&w.studio.path, &bad, &reserved)
            .is_err()
    );
    assert!(!folder.join("Bad.wav").exists());
    let copies = renamed.name_recordings(&w.studio.path, &named, &reserved)?;
    assert_eq!(copies.len(), 1);
    assert_eq!(home.join(&renamed.loose[0].media), folder.join("New.wav"));
    assert_eq!(std::fs::read(folder.join("New.wav"))?, original);
    assert_eq!(std::fs::read(home.join("one.wav"))?, original);
    std::fs::remove_file(folder.join("New.wav"))?;
    let d = w.studio.doc.as_mut().unwrap();
    let clip = &mut d.loose[0];
    clip.offset = 1200;
    clip.props.sync = Some(1500);
    let row = clip.row();
    d.stamp_listed(&row, Some(2400))?;
    let before = doc(&w).clone();
    let mut failed = before.clone();
    failed.loose[1].media = "absent.wav".into();
    let batch = [row.clone(), failed.loose[1].row()].into();
    let old = failed.clone();
    assert!(
        failed
            .compact_listed(&w.studio.path, &batch, &Default::default())
            .is_err()
    );
    assert_eq!(failed, old);
    assert_eq!(std::fs::read_dir(home.join("Audio Files"))?.count(), 0);
    let mut stereo = before.clone();
    stereo.loose[1].offset = 123;
    stereo.loose[1].frames = 500;
    stereo.loose[1].props.events.insert(171);
    let selected = [stereo.loose[1].row()].into();
    stereo.compact_listed(&w.studio.path, &selected, &Default::default())?;
    let mut copied = hound::WavReader::open(home.join(&stereo.loose[1].media))?;
    assert_eq!(copied.duration(), 500);
    assert_eq!(stereo.loose[1].props.events, [48].into());
    assert_eq!(
        copied.samples::<i16>().collect::<hound::Result<Vec<_>>>()?,
        [4000, 9000].repeat(500)
    );
    w.studio.compact_rows([row].into())?;
    let ctx = egui::Context::default();
    let until = Instant::now() + Duration::from_secs(20);
    while w.studio.is_exporting() {
        assert!(Instant::now() < until);
        let _ = ctx.run(Default::default(), |ctx| w.studio.export_window(ctx));
        std::thread::sleep(Duration::from_millis(2));
    }
    let part = &doc(&w).loose[0];
    assert_ne!(part.media, before.loose[0].media, "{}", w.studio.status);
    assert_eq!(
        (
            part.offset,
            part.frames,
            part.props.sync,
            part.user_stamp(48000)
        ),
        (0, 24000, Some(300), Some(2400))
    );
    assert_eq!(
        brotools_engine::inspect_wav(&home.join(&part.media))?.1,
        24000
    );
    assert_eq!(std::fs::read(home.join("one.wav"))?, original);
    w.studio.run(Action::Undo(false))?;
    assert_eq!(doc(&w), &before);
    Ok(())
}
fn spot(w: &mut Window, name: &str) -> Result<Pos2> {
    // The list is below the tracks, which can show the same name.
    let texts = w.shapes(vec![]);
    let at = texts.iter().find_map(|s| match s {
        egui::Shape::Text(t) if t.galley.text() == name && t.pos.y > 450. => Some(t.pos),
        _ => None,
    });
    Ok(at.ok_or(format!("{name} is not in the list"))? + vec2(3., 5.))
}
fn click(w: &mut Window, name: &str, modifiers: Modifiers) -> Result<()> {
    let at = spot(w, name)?;
    w.frame(vec![Event::PointerMoved(at)]);
    w.run(button(at, true, modifiers), modifiers);
    w.run(button(at, false, modifiers), modifiers);
    w.frame(vec![]);
    Ok(())
}
fn take(w: &mut Window, name: &str, to: Pos2) -> Result<()> {
    let from = spot(w, name)?;
    w.frame(vec![Event::PointerMoved(from)]);
    w.frame(button(from, true, Modifiers::NONE));
    w.frame(vec![Event::PointerMoved(from.lerp(to, 0.5))]);
    assert!(!w.studio.held_clips.is_empty());
    w.frame(vec![Event::PointerMoved(to)]);
    Ok(())
}
fn drag(w: &mut Window, name: &str, to: Pos2) -> Result<()> {
    take(w, name, to)?;
    w.frame(button(to, false, Modifiers::NONE));
    w.frame(vec![]);
    assert!(w.studio.held_clips.is_empty());
    Ok(())
}
/// Half of the window is a second here.
fn at(w: &Window, second: f32, track: usize) -> Pos2 {
    w.at(second / 2., track, 0.7)
}
fn names(w: &Window) -> Vec<String> {
    doc(w).clip_list().into_keys().map(|r| r.name).collect()
}
fn chosen(w: &Window) -> Vec<&str> {
    let all = w.studio.clip_list.chosen.iter();
    all.map(|r| r.name.as_str()).collect()
}

#[test]
fn a_clip_lands_by_the_edit_mode() -> Result<()> {
    let mut w = listed()?;
    let before = doc(&w).clone();
    let to = at(&w, 0.6, 0);
    for (keys, expected) in [
        (start::START, 36000),
        (
            start::START | Modifiers::COMMAND | Modifiers::MAC_CMD,
            12000,
        ),
    ] {
        w.studio.put_insertion(36000);
        take(&mut w, "Anna", to)?;
        w.frame(button(to, false, keys));
        assert_eq!(w.clips(0), [(expected, 0, 24000)]);
        w.studio.run(Action::Undo(false))?;
        assert_eq!(doc(&w), &before);
    }
    let end = start::START | Modifiers::COMMAND | Modifiers::MAC_CMD;
    for (keys, expected) in [(start::START, 6000), (end, 48000)] {
        w.studio.span = Some(tools::Span::over(0..=0, &(6000..72000)));
        take(&mut w, "Anna", to)?;
        w.run(vec![Event::PointerMoved(to)], keys);
        let outline = w.studio.held_clips.outline.clone().ok_or("no outline")?.1?;
        assert_eq!(outline[0].at, expected);
        w.frame(button(to, false, keys));
        assert_eq!(w.clips(0), [(expected, 0, 24000)]);
        w.studio.run(Action::Undo(false))?;
    }
    w.studio.span = None;
    w.studio.put_insertion(1000);
    take(&mut w, "Anna", to)?;
    w.studio.held_clips.files = true;
    w.run(vec![Event::PointerMoved(to)], end);
    let outline = w.studio.held_clips.outline.clone().ok_or("no outline")?.1?;
    near(outline[0].at, 28_800);
    w.studio.held_clips.files = false;
    w.frame(button(
        to,
        false,
        start::START | Modifiers::COMMAND | Modifiers::MAC_CMD,
    ));
    assert_eq!(doc(&w), &before);
    assert!(w.studio.held_clips.is_empty());
    drag(&mut w, "Anna", to)?;
    near(w.clips(0)[0].0, 28_800);
    assert_eq!(w.clips(0)[0].2, 24_000);
    let placed = doc(&w).clone();
    w.studio.run(Action::Undo(false))?;
    assert_eq!(doc(&w), &before);
    w.studio.run(Action::Undo(true))?;
    assert_eq!(doc(&w), &placed);
    // Shuffle makes room at the nearest edge.
    w.studio.mode = tools::Mode::Shuffle;
    let start = w.clips(0)[0].0;
    let to = at(&w, 0.65, 0);
    w.studio.put_insertion(start + 1);
    take(&mut w, "Cleo", to)?;
    w.frame(button(to, false, start::START));
    assert_eq!(doc(&w), &placed);
    assert!(
        w.studio.status.contains("Shuffle would"),
        "{}",
        w.studio.status
    );
    drag(&mut w, "Cleo", to)?;
    let clips = w.clips(0);
    assert_eq!(clips.len(), 2);
    assert!(clips.contains(&(start, 0, 48_000)), "{clips:?}");
    assert!(clips.contains(&(start + 48_000, 0, 24_000)), "{clips:?}");
    w.studio.run(Action::Undo(false))?;
    assert_eq!(doc(&w), &placed);
    // The grid takes the start of the clip.
    w.studio.run(Action::Undo(false))?;
    w.studio.mode = tools::Mode::Grid;
    w.studio.grid = brotools_engine::midi::Grid::Quarter;
    let to = at(&w, 0.53, 0);
    drag(&mut w, "Anna", to)?;
    assert_eq!(w.clips(0), [(24_000, 0, 24_000)]);
    w.studio.run(Action::Undo(false))?;
    // Spot asks, and nothing happens before the answer.
    w.studio.mode = tools::Mode::Spot;
    w.studio.units = rulers::Units::Samples;
    for (ends, clips) in [
        (Key::Escape, vec![]),
        (Key::Enter, vec![(12_345, 0, 24_000)]),
    ] {
        let to = at(&w, 0.6, 0);
        drag(&mut w, "Anna", to)?;
        assert!(w.clips(0).is_empty() && w.studio.dialog_open());
        let Some(Dialog::Spot { typed, .. }) = &mut w.studio.clip_list.dialog else {
            panic!("no question")
        };
        near(typed.parse()?, 28_800);
        *typed = "12345".into();
        w.frame(key(ends));
        assert!(w.studio.clip_list.dialog.is_none());
        assert_eq!(w.clips(0), clips, "{}", w.studio.status);
    }
    Ok(())
}
#[test]
fn a_clip_goes_only_where_it_fits() -> Result<()> {
    let mut w = listed()?;
    let keys = Modifiers::COMMAND | Modifiers::ALT;
    let to = at(&w, 0.7, 0);
    take(&mut w, "Anna", to)?;
    w.run(button(to, false, keys), keys);
    assert!(
        w.studio.status.contains("select time"),
        "{}",
        w.studio.status
    );
    assert!(w.clips(0).is_empty());
    w.studio.arrange("", |d| {
        d.tracks[1].pan = wide(0., false);
        Ok(())
    })?;
    click(&mut w, "Anna", Modifiers::NONE)?;
    click(&mut w, "Cleo", Modifiers::COMMAND)?;
    w.studio.mark(tools::Span::over(0..=1, &(4800..28800)))?;
    let source = doc(&w).clone();
    let length = source.loose[2].frames;
    take(&mut w, "Cleo", to)?;
    let plan = w.studio.fit_plan(Some(0))?;
    assert_eq!(plan.seats.len(), 2);
    assert_eq!(plan.seats[1].frames, 24000);
    let release = |w: &mut Window| {
        w.run(button(to, false, keys), keys);
        let since = std::time::Instant::now();
        while w.studio.freezer.busy() {
            assert!(since.elapsed().as_secs() < 30);
            std::thread::sleep(Duration::from_millis(5));
            w.frame(vec![]);
        }
    };
    release(&mut w);
    for (i, frames) in [(0, 24000 * 24000 / length), (1, 24000)] {
        assert_eq!(w.clips(i).len(), 1, "{}", w.studio.status);
        let clip = &doc(&w).tracks[i].clips[0];
        assert_eq!((clip.start, clip.frames), (4800, frames));
    }
    w.studio.run(Action::Undo(false))?;
    assert_eq!(doc(&w), &source);
    let mut w = listed()?;
    w.studio.arrange("", |d| {
        for (i, t) in d.tracks.iter_mut().enumerate() {
            t.pan = wide(0., false);
            t.take = Some(Take {
                group: 9,
                lane: 0,
                side: 1 + i as u8,
            });
        }
        Ok(())
    })?;
    let wav = w.studio.path.parent().unwrap().join("both.wav");
    let bytes = std::fs::read(&wav)?;
    w.studio.mark(tools::Span::over(0..=1, &(2400..38400)))?;
    take(&mut w, "Bert", to)?;
    release(&mut w);
    for i in 0..2 {
        assert_eq!(w.clips(i).len(), 1, "{}", w.studio.status);
        let clip = &doc(&w).tracks[i].clips[0];
        assert_eq!((clip.start, clip.frames), (2400, 36000));
    }
    assert_eq!(std::fs::read(&wav)?, bytes);
    let mut w = listed()?;
    let before = doc(&w).clone();
    for (name, track, why) in [("Bert", 0, "mono track"), ("Anna", 1, "stereo track")] {
        let to = at(&w, 0.2, track);
        drag(&mut w, name, to)?;
        assert!(w.studio.status.ends_with(why), "{}", w.studio.status);
        assert_eq!(doc(&w), &before);
    }
    let to = at(&w, 0.2, 1);
    drag(&mut w, "Bert", to)?;
    assert_eq!(w.clips(1).len(), 1, "{}", w.studio.status);
    w.studio.run(Action::Undo(false))?;
    // Two mono tracks take a side each.
    w.studio.arrange("", |d| {
        d.tracks[1].pan = wide(0., false);
        Ok(())
    })?;
    let to = at(&w, 0.2, 0);
    drag(&mut w, "Bert", to)?;
    let side = |w: &Window, t: usize| {
        let clips = &doc(w).tracks[t].clips;
        clips.iter().map(|c| c.props.channel).collect::<Vec<_>>()
    };
    assert_eq!((side(&w, 0), side(&w, 1)), (vec![Some(0)], vec![Some(1)]));
    w.studio.run(Action::Undo(false))?;
    // Other kinds of tracks take none.
    w.studio.rework("", |d, _, _| {
        d.tracks[0].routing.auxiliary = true;
        Ok([0].into())
    })?;
    let to = at(&w, 0.2, 0);
    drag(&mut w, "Anna", to)?;
    assert!(w.studio.status.contains("does not show clips of this kind"));
    assert!(w.clips(0).is_empty());
    Ok(())
}
#[test]
fn a_frozen_track_takes_no_clip() -> Result<()> {
    let mut w = listed()?;
    let to = at(&w, 0., 0);
    drag(&mut w, "Cleo", to)?;
    w.studio.rework("", |d, _, _| {
        d.tracks[0].inserts = vec![brotools_engine::plugins::Insert::new("comp")];
        Ok([0].into())
    })?;
    w.studio.press_render(0, freeze::Press::Toggle);
    let since = Instant::now();
    while w.studio.taken() {
        assert!(since.elapsed().as_secs() < 60, "the render hangs");
        std::thread::sleep(Duration::from_millis(5));
        w.frame(vec![]);
    }
    let held = doc(&w).clone();
    assert!(held.tracks[0].frozen.is_some(), "{}", w.studio.status);
    let to = at(&w, 0.5, 0);
    drag(&mut w, "Anna", to)?;
    assert!(w.studio.status.contains("frozen"), "{}", w.studio.status);
    assert_eq!(doc(&w), &held);
    // Nor does the clip on it get another name.
    let row = held.loose[2].row();
    assert!(
        w.studio
            .rename_listed(vec![(row.clone(), "Dora".into())])
            .is_err()
    );
    assert_eq!(doc(&w), &held);
    Ok(())
}
#[test]
fn escape_ends_a_drag() -> Result<()> {
    let mut w = listed()?;
    let before = doc(&w).clone();
    let to = at(&w, 0.6, 0);
    take(&mut w, "Anna", to)?;
    w.frame(key(Key::Escape));
    assert!(w.studio.held_clips.is_empty());
    w.frame(button(to, false, Modifiers::NONE));
    w.frame(vec![]);
    assert_eq!(doc(&w), &before);
    Ok(())
}
#[test]
fn an_empty_place_makes_new_tracks() -> Result<()> {
    let mut w = listed()?;
    let before = doc(&w).clone();
    let empty = at(&w, 0.6, 1) + vec2(0., 80.);
    drag(&mut w, "Bert", empty)?;
    let new = doc(&w).tracks.last().unwrap();
    assert_eq!((doc(&w).tracks.len(), new.name.as_str()), (3, "Bert"));
    assert!(new.pan.is_some_and(|p| p.right.is_some()));
    near(new.clips[0].start, 28_800);
    w.studio.run(Action::Undo(false))?;
    assert_eq!(doc(&w), &before);
    // Several make a track each, or one for each width.
    for (in_a_row, tracks) in [(false, 5), (true, 4)] {
        w.studio.clip_list.in_a_row = in_a_row;
        click(&mut w, "Anna", Modifiers::NONE)?;
        click(&mut w, "Cleo", Modifiers::SHIFT)?;
        assert_eq!(chosen(&w), ["Anna", "Bert", "Cleo"]);
        drag(&mut w, "Bert", empty)?;
        assert_eq!(doc(&w).tracks.len(), tracks, "{}", w.studio.status);
        if in_a_row {
            let clips = w.clips(2);
            let first = clips[0].0;
            assert_eq!(clips, [(first, 0, 24_000), (first + 24_000, 0, 48_000)]);
        }
        w.studio.run(Action::Undo(false))?;
        assert_eq!(doc(&w), &before);
    }
    Ok(())
}
#[test]
fn several_clips_go_to_the_tracks_below() -> Result<()> {
    let mut w = listed()?;
    click(&mut w, "Anna", Modifiers::NONE)?;
    click(&mut w, "Bert", Modifiers::COMMAND)?;
    assert_eq!(chosen(&w), ["Anna", "Bert"]);
    let to = at(&w, 0.2, 0);
    drag(&mut w, "Bert", to)?;
    assert_eq!(
        (w.clips(0).len(), w.clips(1).len()),
        (1, 1),
        "{}",
        w.studio.status
    );
    assert_eq!(w.clips(0)[0].0, w.clips(1)[0].0);
    w.studio.run(Action::Undo(false))?;
    let before = doc(&w).clone();
    // There is one track too few for these, so none is placed.
    click(&mut w, "Bert", Modifiers::NONE)?;
    click(&mut w, "Cleo", Modifiers::COMMAND)?;
    let to = at(&w, 0.2, 1);
    drag(&mut w, "Bert", to)?;
    assert!(w.studio.status.contains("not enough tracks"));
    assert_eq!(doc(&w), &before);
    // On one track they follow each other, and make room together.
    click(&mut w, "Anna", Modifiers::NONE)?;
    click(&mut w, "Cleo", Modifiers::COMMAND)?;
    w.studio.clip_list.in_a_row = true;
    let to = at(&w, 0., 0);
    drag(&mut w, "Anna", to)?;
    assert_eq!(w.clips(0), [(0, 0, 24_000), (24_000, 0, 48_000)]);
    w.studio.mode = tools::Mode::Shuffle;
    drag(&mut w, "Anna", to)?;
    let mut clips = w.clips(0);
    clips.sort_unstable();
    let starts = clips.iter().map(|c| c.0).collect::<Vec<_>>();
    assert_eq!(starts, [0, 24_000, 72_000, 96_000]);
    Ok(())
}
#[test]
fn a_deleted_clip_stays_in_the_list() -> Result<()> {
    let mut w = Window::new()?;
    w.list = true;
    let before = doc(&w).clone();
    assert_eq!(names(&w), ["one", "two"]);
    w.studio.selection = Some((0, 0));
    w.studio.run(Action::Delete)?;
    assert!(w.clips(0).is_empty());
    assert_eq!((names(&w).len(), doc(&w).loose.len()), (2, 1));
    let gone = doc(&w).clone();
    w.studio.run(Action::Undo(false))?;
    assert_eq!(doc(&w), &before);
    w.studio.run(Action::Undo(true))?;
    assert_eq!(doc(&w), &gone);
    // Also with its track, and after the session was saved.
    w.studio.pick(1);
    w.studio.track_do(board::Do::Delete);
    if w.studio.board.dialog.is_some() {
        w.frame(vec![]);
        w.frame(key(Key::Enter));
    }
    assert_eq!(doc(&w).tracks.len(), 1, "{}", w.studio.status);
    assert_eq!(doc(&w).loose.len(), 2);
    w.studio.run(Action::Save(false))?;
    let path = w.studio.path.clone();
    let saved = Session::load(&path)?;
    assert_eq!(saved.loose, doc(&w).loose);
    let mut other = Studio::default();
    other.run(Action::Open(path))?;
    assert_eq!(other.doc.as_ref().unwrap().clip_list().len(), 2);
    // From there it goes back onto a track.
    w.frame(vec![]);
    let to = w.at(0.5, 0, 0.7);
    drag(&mut w, "one", to)?;
    assert_eq!(w.clips(0).len(), 1, "{}", w.studio.status);
    Ok(())
}
#[test]
fn a_cut_or_another_name_leaves_nothing_behind_but_a_deleted_part() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.cursor = 12_000;
    w.studio.selection = Some((0, 0));
    w.studio.run(Action::Split)?;
    assert!(doc(&w).loose.is_empty());
    assert_eq!(names(&w), ["one", "one", "two"]);
    let named = vec![((1, 0), "Second".to_owned())];
    w.studio
        .run(Action::Command(edits::Command::Rename(named)))?;
    assert!(doc(&w).loose.is_empty());
    assert_eq!(names(&w), ["Second", "one", "one"]);
    // Both parts are clips of their own, also when both go at once.
    let parts = [(0, 12_000), (12_000, 36_000)];
    let loose = |w: &Window| {
        let all = doc(w).loose.iter().map(|c| (c.offset, c.frames));
        all.collect::<Vec<_>>()
    };
    w.studio.selection = Some((0, 1));
    w.studio.run(Action::Delete)?;
    assert_eq!(loose(&w), parts[1..]);
    w.studio.run(Action::Undo(false))?;
    w.studio.span = Some(tools::Span::over(0..=0, &(0..48_000)));
    w.studio.run(Action::ClearRange)?;
    assert_eq!(loose(&w), parts);
    // A trim takes nothing off either.
    w.studio.run(Action::Undo(false))?;
    w.studio
        .run(Action::Edge(0, 1, tools::Zone::TrimEnd, 30_000))?;
    assert!(doc(&w).loose.is_empty(), "{:?}", loose(&w));
    // Each is dragged and heard as what it is.
    w.list = true;
    w.frame(vec![]);
    w.frame(vec![]);
    let to = w.at(0.1, 1, 0.7);
    take(&mut w, "one (0:00.000–0:00.250)", to)?;
    let held = &w.studio.held_clips.clips[0].0;
    assert_eq!((held.offset, held.frames), (0, 12_000));
    Ok(())
}
#[test]
fn linked_sides_are_one_row() -> Result<()> {
    let mut w = Window::new()?;
    let split = |d: &mut Session| {
        for (n, t) in d.tracks.iter_mut().enumerate() {
            let side = 1 + n as u8;
            t.take = Some(Take {
                group: 9,
                lane: 0,
                side,
            });
        }
    };
    w.studio.rework("", |d, _, _| {
        split(d);
        Ok([0].into())
    })?;
    assert_eq!(names(&w), ["one + two"]);
    let one = doc(&w).clone();
    w.studio.selection = Some((0, 0));
    w.studio.run(Action::Delete)?;
    assert!(w.clips(0).is_empty() && w.clips(1).is_empty());
    let [kept] = &doc(&w).loose[..] else {
        panic!("{:?}", doc(&w).loose)
    };
    let right = one.tracks[1].clips[0].media.clone();
    assert_eq!(kept.right.as_ref().map(|r: &Side| &r.media), Some(&right));
    // Both sides come back together.
    w.list = true;
    w.frame(vec![]);
    w.frame(vec![]);
    let to = w.at(0.5, 1, 0.7);
    drag(&mut w, "one + two", to)?;
    let media = |t: usize| doc(&w).tracks[t].clips[0].media.clone();
    assert_eq!(
        (media(0), media(1)),
        (one.tracks[0].clips[0].media.clone(), right)
    );
    assert_eq!(w.clips(0), w.clips(1));
    Ok(())
}
#[test]
fn the_menu_selects_finds_sorts_and_shows() -> Result<()> {
    let mut w = listed()?;
    let to = at(&w, 0.2, 0);
    drag(&mut w, "Anna", to)?;
    for (what, rows) in [
        (Do::All, &["Anna", "Bert", "Cleo"][..]),
        (Do::Unused, &["Bert", "Cleo"]),
        (Do::UnusedParts, &[]),
        (Do::Offline, &[]),
    ] {
        w.studio.clip_list_do(what);
        assert_eq!(chosen(&w), rows, "{what:?}");
    }
    let shown = |w: &mut Window| {
        w.studio.sync_list();
        let rows = w.studio.clip_list.rows.iter();
        rows.map(|r| r.row.name.clone()).collect::<Vec<_>>()
    };
    w.studio.clip_list_do(Do::Find);
    w.frame(vec![]);
    w.frame(vec![Event::Text("ER".into())]);
    w.frame(key(Key::Enter));
    assert_eq!(shown(&mut w), ["Bert"]);
    // Only what shows is selected.
    w.studio.clip_list_do(Do::All);
    assert_eq!(chosen(&w), ["Bert"]);
    w.studio.clip_list_do(Do::ClearFind);
    w.studio.clip_list.sort = By::Length;
    assert_eq!(shown(&mut w), ["Anna", "Bert", "Cleo"]);
    w.studio.clip_list.descending = true;
    assert_eq!(shown(&mut w), ["Cleo", "Bert", "Anna"]);
    w.studio.clip_list.hide_whole = true;
    assert_eq!(shown(&mut w), ["Anna"]);
    (w.studio.clip_list.hide_whole, w.studio.clip_list.hide_parts) = (false, true);
    assert_eq!(shown(&mut w), ["Cleo", "Bert"]);
    // A recording that is gone is offline.
    let file = w.studio.path.parent().unwrap().join("both.wav");
    std::fs::rename(&file, file.with_extension("away"))?;
    w.studio.clip_list.hide_parts = false;
    w.studio.clip_list_do(Do::Offline);
    assert_eq!(chosen(&w), ["Bert"]);
    Ok(())
}
#[test]
fn remove_takes_only_unused_clips_off_the_list() -> Result<()> {
    let mut w = listed()?;
    let to = at(&w, 0.2, 0);
    drag(&mut w, "Anna", to)?;
    let before = doc(&w).clone();
    w.studio.clip_list_do(Do::All);
    w.studio.clip_list_do(Do::Clear);
    w.frame(vec![]);
    w.frame(key(Key::Escape));
    assert_eq!(doc(&w), &before);
    w.studio.clip_list_do(Do::Clear);
    w.frame(vec![]);
    w.frame(key(Key::Enter));
    assert_eq!(names(&w), ["Anna"]);
    assert_eq!(
        w.studio.status,
        "Removed 2 clips from the list · 1 on tracks stay"
    );
    assert_eq!(doc(&w).tracks, before.tracks);
    let home = w.studio.path.parent().unwrap().to_owned();
    assert!(home.join("both.wav").exists() && home.join("one.wav").exists());
    w.studio.run(Action::Undo(false))?;
    assert_eq!(doc(&w), &before);
    // What is on a track is not cleared at all.
    click(&mut w, "Anna", Modifiers::NONE)?;
    assert!(w.studio.clear_listed(false).is_err());
    assert_eq!(doc(&w), &before);
    w.studio.clear_listed(true)?;
    assert_eq!(names(&w), ["Anna"]);
    Ok(())
}
#[test]
fn clips_get_other_names_one_after_the_other() -> Result<()> {
    let mut w = listed()?;
    let to = at(&w, 0.2, 0);
    drag(&mut w, "Anna", to)?;
    let before = doc(&w).clone();
    w.studio.clip_list_do(Do::All);
    w.studio.clip_list_do(Do::Rename);
    for name in ["Xaver", " ", "Yves", "Zoe"] {
        let Some(Dialog::Rename { left, .. }) = &mut w.studio.clip_list.dialog else {
            panic!("no question")
        };
        left.last_mut().unwrap().1 = name.into();
        w.frame(key(Key::Enter));
    }
    assert_eq!(names(&w), ["Xaver", "Yves", "Zoe"]);
    assert_eq!(doc(&w).tracks[0].clips[0].listed_name(), "Xaver");
    assert_eq!(chosen(&w), ["Xaver", "Yves", "Zoe"]);
    w.studio.run(Action::Undo(false))?;
    assert_eq!(doc(&w), &before);
    Ok(())
}
#[test]
fn a_clip_is_heard_by_itself() -> Result<()> {
    let mut w = listed()?;
    let before = doc(&w).clone();
    let path = w.studio.path.clone();
    for clip in &before.loose {
        let one = alone(&before, &path, clip)?;
        let [track] = &one.tracks[..] else { panic!() };
        assert_eq!((track.clips.len(), track.clips[0].start), (1, 0));
        assert_eq!(one.prepare(&path)?.end(), clip.frames);
    }
    click(&mut w, "Bert", Modifiers::ALT)?;
    assert_eq!(w.studio.status, "Playing Bert");
    assert!(chosen(&w).is_empty());
    assert_eq!(doc(&w), &before);
    Ok(())
}
#[test]
fn a_track_without_a_width_takes_both() -> Result<()> {
    let mut w = listed()?;
    let plain = |t: &mut Track| t.pan = None;
    w.studio.arrange("", |d| {
        d.tracks.iter_mut().for_each(plain);
        Ok(())
    })?;
    for (name, track) in [("Anna", 0), ("Bert", 1)] {
        let to = at(&w, 0.2, track);
        drag(&mut w, name, to)?;
        assert_eq!(w.clips(track).len(), 1, "{}", w.studio.status);
    }
    Ok(())
}

#[test]
fn one_of_two_names_for_a_place_is_kept() -> Result<()> {
    let mut w = Window::new()?;
    // The same part of one recording, at one time, on two tracks.
    w.studio.arrange("", |d| {
        d.tracks[1].clips = d.tracks[0].clips.clone();
        for (t, name) in d.tracks.iter_mut().zip(["Vocal", "Guide"]) {
            t.clips[0].props.name = Some(name.into());
        }
        Ok(())
    })?;
    w.studio.selection = Some((0, 0));
    w.studio.run(Action::Delete)?;
    assert_eq!(names(&w), ["Guide", "Vocal"]);
    w.studio.run(Action::Undo(false))?;
    // Nor do two of them on one track stand in for each other.
    w.studio.arrange("", |d| {
        let vocal = d.tracks[0].clips[0].clone();
        d.tracks[1].clips.push(vocal);
        d.tracks[0].clips.clear();
        Ok(())
    })?;
    w.studio.selection = Some((1, 1));
    w.studio.run(Action::Delete)?;
    assert_eq!(names(&w), ["Guide", "Vocal"]);
    Ok(())
}
#[test]
fn stacked_sides_are_paired_as_edits_pair_them() -> Result<()> {
    let w = Window::new()?;
    let mut d = doc(&w).clone();
    let clip = |file: &str, layer| {
        let mut clip = d.tracks[0].clips[0].clone();
        clip.media = file.into();
        clip.sha256 = None;
        clip.props.layer = layer;
        clip
    };
    let sides = |a: &str, b: &str, layers: [i32; 2]| vec![clip(a, layers[0]), clip(b, layers[1])];
    let left = sides("A.L.wav", "B.L.wav", [1, 2]);
    let right = sides("A.R.wav", "B.R.wav", [1, 2]);
    let turned = sides("B.R.wav", "A.R.wav", [2, 1]);
    let level = sides("B.R.wav", "A.R.wav", [1, 2]);
    for (n, t) in d.tracks.iter_mut().enumerate() {
        t.take = Some(Take {
            group: 9,
            lane: 0,
            side: 1 + n as u8,
        });
    }
    let apart = ["A.L", "A.R", "B.L", "B.R"];
    for (right, rows) in [
        (right, &["A (Stereo)", "B (Stereo)"][..]),
        // Not the same clips in the same order.
        (turned, &apart),
        // The order says one thing, and the names another.
        (level, &apart),
    ] {
        (d.tracks[0].clips, d.tracks[1].clips) = (left.clone(), right);
        let names = d.clip_list().into_keys().map(|r| r.name);
        assert_eq!(names.collect::<Vec<_>>(), rows);
    }
    Ok(())
}
/// Adds mono tracks to a window.
fn more(w: &mut Window, count: usize) -> Result<()> {
    w.studio.rework("", |d, _, _| {
        let names = (0..count).map(|n| (format!("More {n}"), false));
        let new = dialogs::audio_tracks(d, &names.collect::<Vec<_>>());
        d.tracks.extend(new);
        Ok([0].into())
    })
}
#[test]
fn no_clip_of_a_drop_goes_on_to_another_track() -> Result<()> {
    let mut w = listed()?;
    more(&mut w, 1)?;
    w.studio.arrange("", |d| {
        d.tracks[1].pan = wide(0., false);
        Ok(())
    })?;
    // On the second of three mono tracks lies a locked clip.
    let to = at(&w, 0.2, 1);
    drag(&mut w, "Cleo", to)?;
    let start = w.clips(1)[0].0;
    w.studio.arrange("", |d| {
        d.toggle_edit_lock(&[(1, 0)].into())?;
        Ok(())
    })?;
    let locked = doc(&w).clone();
    click(&mut w, "Anna", Modifiers::NONE)?;
    click(&mut w, "Cleo", Modifiers::COMMAND)?;
    let to = at(&w, 0.3, 0);
    drag(&mut w, "Anna", to)?;
    assert!(w.studio.status.contains("locked"), "{}", w.studio.status);
    assert_eq!(doc(&w), &locked);
    // Shuffle has no room beside it either.
    w.studio.mode = tools::Mode::Shuffle;
    click(&mut w, "Anna", Modifiers::NONE)?;
    let to = w.at((start as f32 / 48_000. + 0.01) / 2., 1, 0.7);
    drag(&mut w, "Anna", to)?;
    assert!(w.studio.status.starts_with("Error"), "{}", w.studio.status);
    assert_eq!(doc(&w), &locked);
    w.studio.mode = tools::Mode::Slip;
    // An unfit track stops them just the same.
    w.studio.arrange("", |d| {
        d.tracks[1].clips.clear();
        d.tracks[1].pan = wide(0., true);
        Ok(())
    })?;
    let unfit = doc(&w).clone();
    click(&mut w, "Anna", Modifiers::NONE)?;
    click(&mut w, "Cleo", Modifiers::COMMAND)?;
    let to = at(&w, 0.3, 0);
    drag(&mut w, "Anna", to)?;
    assert!(
        w.studio.status.ends_with("stereo track"),
        "{}",
        w.studio.status
    );
    assert_eq!(doc(&w), &unfit);
    Ok(())
}
#[test]
fn a_hidden_side_takes_no_clip() -> Result<()> {
    let mut w = listed()?;
    w.studio.rework("", |d, _, _| {
        for (n, t) in d.tracks.iter_mut().enumerate() {
            t.pan = None;
            t.take = Some(Take {
                group: 9,
                lane: 0,
                side: 1 + n as u8,
            });
        }
        d.tracks[1].props.hidden = true;
        Ok([0].into())
    })?;
    let before = doc(&w).clone();
    let to = at(&w, 0.2, 0);
    for mode in [tools::Mode::Slip, tools::Mode::Shuffle] {
        w.studio.mode = mode;
        drag(&mut w, "Bert", to)?;
        assert!(w.studio.status.contains("is hidden"), "{}", w.studio.status);
        assert_eq!(doc(&w), &before);
    }
    w.studio.arrange("", |d| {
        d.tracks[1].props.hidden = false;
        Ok(())
    })?;
    drag(&mut w, "Bert", to)?;
    assert_eq!((w.clips(0).len(), w.clips(1).len()), (1, 1));
    Ok(())
}
#[test]
fn a_drop_belongs_to_the_session_it_began_in() -> Result<()> {
    let mut w = listed()?;
    // The clip that is held goes away with its edit.
    w.studio.arrange("", |d| {
        let mut clip = d.loose[0].clone();
        clip.props.name = Some("Dora".into());
        d.loose.push(clip);
        Ok(())
    })?;
    w.frame(vec![]);
    let to = at(&w, 0.6, 0);
    take(&mut w, "Dora", to)?;
    w.studio.run(Action::Undo(false))?;
    let before = doc(&w).clone();
    w.frame(button(to, false, Modifiers::NONE));
    w.frame(vec![]);
    assert_eq!(doc(&w), &before);
    assert!(w.studio.status.contains(CHANGED), "{}", w.studio.status);
    // The tracks change places while Spot asks.
    w.studio.mode = tools::Mode::Spot;
    drag(&mut w, "Anna", to)?;
    assert!(w.studio.clip_list.dialog.is_some());
    w.studio.rework("", |d, _, _| {
        d.tracks.swap(0, 1);
        Ok([0].into())
    })?;
    let swapped = doc(&w).clone();
    w.frame(key(Key::Enter));
    assert_eq!(doc(&w), &swapped);
    assert!(w.studio.status.contains(CHANGED), "{}", w.studio.status);
    // Another session closes the question, and takes nothing over.
    let to = at(&w, 0.6, 0);
    drag(&mut w, "Bert", to)?;
    assert!(w.studio.clip_list.dialog.is_some());
    click_only(&mut w)?;
    w.studio.clip_list.find = "a".into();
    let path = w.studio.path.with_file_name("other.brotools");
    doc(&w).save_new(&path)?;
    w.studio.saved = w.studio.doc.clone();
    w.studio.run(Action::Open(path))?;
    let bin = &w.studio.clip_list;
    assert!(bin.dialog.is_none() && bin.chosen.is_empty() && bin.find.is_empty());
    assert!(bin.anchor.is_none() && w.studio.board.sought.is_none());
    Ok(())
}
/// Chooses the first row, whatever is asked meanwhile.
fn click_only(w: &mut Window) -> Result<()> {
    let row = doc(w).loose[0].row();
    w.studio.clip_list.chosen = [row.clone()].into();
    w.studio.clip_list.anchor = Some(row.clone());
    w.studio.board.sought = Some((row, false));
    Ok(())
}
#[test]
fn a_time_beyond_every_timeline_is_refused() -> Result<()> {
    let mut w = listed()?;
    w.studio.mode = tools::Mode::Spot;
    w.studio.units = rulers::Units::Samples;
    let before = doc(&w).clone();
    let latest = brotools_engine::LATEST;
    for (time, fits) in [
        (1_000_000_000_000_000_000, false),
        (latest - 23_999, false),
        (latest - 24_000, true),
    ] {
        let to = at(&w, 0.6, 0);
        drag(&mut w, "Anna", to)?;
        let Some(Dialog::Spot { typed, .. }) = &mut w.studio.clip_list.dialog else {
            panic!("no question")
        };
        *typed = time.to_string();
        w.frame(key(Key::Enter));
        assert_eq!(doc(&w) != &before, fits, "{}", w.studio.status);
    }
    // All of it can be drawn.
    w.studio.show.samples = true;
    w.studio.show.timecode = true;
    w.studio.zoom = 1.;
    w.frame(vec![]);
    // Nothing makes room that would push others past the end.
    w.studio.mode = tools::Mode::Shuffle;
    let held = w.studio.grip(vec![before.loose[0].clone()])?;
    let far = doc(&w).clone();
    assert!(w.studio.put_listed(&held, Some(0), 0).is_err());
    assert_eq!(doc(&w), &far);
    Ok(())
}
#[test]
fn names_can_be_exchanged() -> Result<()> {
    let mut w = listed()?;
    // Two parts of one recording, so only the length tells them apart.
    let before = doc(&w).clone();
    let [anna, _, cleo] = [0, 1, 2].map(|n| before.loose[n].row());
    let to = |a: &str, b: &str| vec![(anna.clone(), a.into()), (cleo.clone(), b.into())];
    w.studio.rename_listed(to("Cleo", "Anna"))?;
    let of = |w: &Window, n: usize| doc(w).loose[n].listed_name();
    assert_eq!((of(&w, 0), of(&w, 2)), ("Cleo".into(), "Anna".into()));
    assert_eq!(chosen(&w), ["Anna", "Cleo"]);
    w.studio.run(Action::Undo(false))?;
    // A name that is on its way through the other one stays its own.
    w.studio.rename_listed(to("Cleo", "Dora"))?;
    assert_eq!((of(&w, 0), of(&w, 2)), ("Cleo".into(), "Dora".into()));
    w.studio.run(Action::Undo(false))?;
    // One clip under two names cannot get only one of them.
    w.studio.arrange("", |d| {
        d.loose[2].frames = d.loose[0].frames;
        Ok(())
    })?;
    let alike = doc(&w).clone();
    let [anna, cleo] = [0, 2].map(|n| alike.loose[n].row());
    for named in [
        vec![(anna.clone(), "Cleo".into())],
        vec![(anna, "Dora".into()), (cleo, "Dora".into())],
    ] {
        assert!(w.studio.rename_listed(named).is_err());
        assert_eq!(doc(&w), &alike);
    }
    Ok(())
}
#[test]
fn commands_leave_alone_what_does_not_show() -> Result<()> {
    let mut w = listed()?;
    w.studio.clip_list_do(Do::All);
    assert_eq!(chosen(&w).len(), 3);
    // What went out of sight is not selected when it comes back.
    w.studio.clip_list.find = "Bert".into();
    w.frame(vec![]);
    w.studio.clip_list.find.clear();
    w.frame(vec![]);
    assert_eq!(chosen(&w), ["Bert"]);
    w.studio.clip_list_do(Do::All);
    w.studio.clip_list.find = "Bert".into();
    w.studio.clear_listed(false)?;
    assert_eq!(names(&w), ["Anna", "Cleo"]);
    // Nor are they chosen again once they show.
    w.studio.clip_list_do(Do::ClearFind);
    assert!(w.studio.listed_rows().is_empty());
    // The same for a clip that is selected on its track.
    let to = at(&w, 0.2, 0);
    w.frame(vec![]);
    drag(&mut w, "Anna", to)?;
    w.studio.picked();
    w.studio.selection = Some((0, 0));
    let on = |w: &mut Window| w.studio.listed_rows().len();
    assert_eq!(on(&mut w), 1);
    w.studio.clip_list.find = "Cleo".into();
    assert_eq!(on(&mut w), 0);
    Ok(())
}
#[test]
fn a_lane_out_of_whose_track_is_scrolled_takes_no_clip() -> Result<()> {
    let mut w = listed()?;
    let before = doc(&w).clone();
    // The track is above the view, and its lanes fill the rest.
    let ctx = egui::Context::default();
    let area = Rect::from_min_size(pos2(200., 100.), vec2(800., 300.));
    for (end, tracks) in [(350., 2), (150., 3)] {
        w.studio.held_clips = w.studio.grip(vec![before.loose[0].clone()])?;
        let let_go = egui::RawInput {
            events: button(pos2(400., 200.), false, Modifiers::NONE),
            ..Default::default()
        };
        let _ = ctx.run(Default::default(), |_| {});
        let _ = ctx.run(let_go, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let at = pos2(400., 200.);
                w.studio
                    .drop_clip(ui, area, (&[], end), at, (400., 0, 0.01));
            });
        });
        assert_eq!(doc(&w).tracks.len(), tracks, "{}", w.studio.status);
    }
    Ok(())
}
#[test]
fn the_outline_is_where_the_clips_go() -> Result<()> {
    let mut w = listed()?;
    more(&mut w, 1)?;
    w.studio.arrange("", |d| {
        d.tracks[1].pan = wide(0., false);
        Ok(())
    })?;
    // Bert takes two of the three mono tracks, and Cleo the last one.
    let to = at(&w, 0.3, 0);
    click(&mut w, "Bert", Modifiers::NONE)?;
    click(&mut w, "Cleo", Modifiers::COMMAND)?;
    for mode in [tools::Mode::Slip, tools::Mode::Shuffle] {
        w.studio.mode = mode;
        take(&mut w, "Bert", to)?;
        let outline = w.studio.held_clips.outline.clone().ok_or("no outline")?.1?;
        let seats = outline
            .iter()
            .flat_map(|s| s.parts.iter().map(|p| (p.0, s.at, s.frames)));
        let seats = seats.collect::<Vec<_>>();
        w.frame(button(to, false, Modifiers::NONE));
        w.frame(vec![]);
        let laid = (0..3).flat_map(|t| w.clips(t).into_iter().map(move |c| (t, c.0, c.2)));
        assert_eq!(seats, laid.collect::<Vec<_>>(), "{}", w.studio.status);
        assert_eq!(seats.len(), 3);
        w.studio.run(Action::Undo(false))?;
    }
    // Where nothing can go, that shows before the button comes up.
    let to = at(&w, 0.3, 2);
    take(&mut w, "Bert", to)?;
    let outline = &w.studio.held_clips.outline.as_ref().ok_or("no outline")?.1;
    assert!(outline.as_ref().is_err_and(|e| e.ends_with("mono track")));
    w.frame(key(Key::Escape));
    assert!(w.studio.held_clips.is_empty());
    Ok(())
}
#[test]
fn spot_asks_on_the_track_list_too() -> Result<()> {
    let mut w = listed()?;
    let before = doc(&w).clone();
    let ctx = egui::Context::default();
    let drop = |w: &mut Window| -> Result<()> {
        w.studio.held_clips = w.studio.grip(vec![before.loose[0].clone()])?;
        let let_go = egui::RawInput {
            events: button(pos2(40., 40.), false, Modifiers::NONE),
            ..Default::default()
        };
        let _ = ctx.run(let_go, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| w.studio.track_list(ui));
        });
        Ok(())
    };
    w.studio.mode = tools::Mode::Spot;
    w.studio.units = rulers::Units::Samples;
    drop(&mut w)?;
    assert_eq!(doc(&w), &before);
    let Some(Dialog::Spot {
        typed, onto: None, ..
    }) = &w.studio.clip_list.dialog
    else {
        panic!("no question")
    };
    assert_eq!(typed, "0");
    w.frame(key(Key::Escape));
    assert_eq!(doc(&w), &before);
    w.studio.mode = tools::Mode::Slip;
    drop(&mut w)?;
    assert_eq!(w.clips(2), [(0, 0, 24_000)], "{}", w.studio.status);
    Ok(())
}
#[test]
fn a_file_is_offline_as_soon_as_that_is_asked() -> Result<()> {
    let mut w = listed()?;
    let file = w.studio.path.with_file_name("both.wav");
    let away = file.with_extension("away");
    w.frame(vec![]);
    std::fs::rename(&file, &away)?;
    w.studio.clip_list_do(Do::Offline);
    assert_eq!(chosen(&w), ["Bert"]);
    std::fs::rename(&away, &file)?;
    // Another program was in front, where the drive was connected.
    let offline = |w: &Window| {
        let rows = w.studio.clip_list.rows.iter();
        rows.filter(|s| s.channels.is_none()).count()
    };
    assert_eq!(offline(&w), 1);
    w.frame(vec![Event::WindowFocused(true)]);
    let since = Instant::now();
    while offline(&w) > 0 {
        // Sooner than without that.
        assert!(since.elapsed() < WATCH, "nobody looked");
        thread::sleep(Duration::from_millis(10));
        w.frame(vec![]);
    }
    // Either side of a stereo clip can be missing.
    w.studio.arrange("", |d| {
        d.loose[0].right = Some(Side {
            media: "gone.wav".into(),
            sha256: None,
        });
        Ok(())
    })?;
    w.frame(vec![]);
    assert_eq!(offline(&w), 1);
    Ok(())
}
#[test]
fn a_long_list_is_not_made_anew_for_every_picture() -> Result<()> {
    let mut w = Window::new()?;
    const MANY: u64 = 10_000;
    let clip = doc(&w).tracks[0].clips[0].clone();
    for coincident in [false, true] {
        let mut d = doc(&w).clone();
        for (n, t) in d.tracks.iter_mut().enumerate() {
            t.take = Some(Take {
                group: 9,
                lane: 0,
                side: 1 + n as u8,
            });
            let part = |k| {
                let mut clip = clip.clone();
                clip.props.name = Some(format!("Part {k}"));
                clip.frames = 100;
                clip.offset = k;
                clip.start = if coincident { 0 } else { k * 100 };
                clip
            };
            t.clips = (0..MANY).map(part).collect();
        }
        let since = Instant::now();
        assert_eq!(d.clip_list().len(), MANY as usize);
        let whole = since.elapsed();
        w.studio.doc = Some(d);
        w.studio.edits += 1;
        w.studio.sync_list();
        let rows = w.studio.clip_list.rows.clone();
        let since = Instant::now();
        for _ in 0..10 {
            w.studio.sync_list();
        }
        let each = since.elapsed() / 10;
        assert!(Rc::ptr_eq(&rows, &w.studio.clip_list.rows));
        println!("{coincident}: made in {whole:?}, looked at in {each:?}");
        // Comparing each side with all others would take 100 million steps.
        assert!(whole.as_secs() < 5, "{whole:?}");
    }
    Ok(())
}

#[test]
fn a_deleted_name_is_kept_when_another_takes_its_place() -> Result<()> {
    let mut w = Window::new()?;
    // Two copies of one part, one behind the other.
    w.studio.arrange("", |d| {
        let mut guide = d.tracks[0].clips[0].clone();
        guide.start = 48_000;
        guide.props.name = Some("Guide".into());
        d.tracks[0].clips[0].props.name = Some("Vocal".into());
        d.tracks[0].clips.push(guide);
        d.tracks[1].clips.clear();
        Ok(())
    })?;
    let two = doc(&w).clone();
    w.studio.mode = tools::Mode::Shuffle;
    w.studio.selection = Some((0, 0));
    w.studio.run(Action::Delete)?;
    assert_eq!(w.clips(0), [(0, 0, 48_000)]);
    assert_eq!(names(&w), ["Guide", "Vocal"]);
    w.studio.run(Action::Undo(false))?;
    assert_eq!(doc(&w), &two);
    // The rest of a clip that lost its beginning has moved, and is still there.
    w.studio.span = Some(tools::Span::over(0..=0, &(0..12_000)));
    w.studio.run(Action::ClearRange)?;
    assert_eq!(w.clips(0)[0], (0, 12_000, 36_000));
    assert!(doc(&w).loose.is_empty(), "{:?}", names(&w));
    w.studio.run(Action::Undo(false))?;
    // A copy that was made before says nothing about the clip that it covers.
    w.studio.mode = tools::Mode::Slip;
    let first = Some(tools::Span::over(0..=0, &(0..48_000)));
    w.studio.span = first.clone();
    w.studio.run(Action::Copy(false))?;
    let named = vec![((0, 0), "Later".to_owned())];
    w.studio
        .run(Action::Command(edits::Command::Rename(named)))?;
    assert_eq!(names(&w), ["Guide", "Later"]);
    w.studio.span = first;
    w.studio.run(Action::Paste)?;
    assert_eq!(
        names(&w),
        ["Guide", "Later", "Vocal"],
        "{}",
        w.studio.status
    );
    // Where nothing tells what became of a clip, it is kept.
    let mut next = two.clone();
    next.tracks[0].clips[0].frames -= 1;
    next.tracks[0].clips[0].props.mark = Default::default();
    next.keep_listed(&two);
    assert_eq!(next.loose.len(), 1);
    Ok(())
}
#[test]
fn a_lone_pair_of_different_sounds_stays_apart() -> Result<()> {
    let w = Window::new()?;
    let mut d = doc(&w).clone();
    for (n, t) in d.tracks.iter_mut().enumerate() {
        t.take = Some(Take {
            group: 9,
            lane: 0,
            side: 1 + n as u8,
        });
    }
    for (left, right, rows) in [
        ("A.L.wav", "A.R.wav", 1),
        ("A.wav", "B.wav", 1),
        ("A.L.wav", "B.R.wav", 2),
        ("A.R.wav", "A.L.wav", 2),
        ("A.L.wav", "A.wav", 2),
        ("one/A.L.wav", "two/A.R.wav", 2),
    ] {
        d.tracks[0].clips[0].media = left.into();
        d.tracks[1].clips[0].media = right.into();
        assert_eq!(d.clip_list().len(), rows, "{left} {right}");
    }
    Ok(())
}
#[test]
fn a_drop_does_not_outlive_any_edit() -> Result<()> {
    let mut w = listed()?;
    let ride = |w: &mut Window| {
        w.studio.arrange("", |d| {
            let point = |frame, gain| brotools_engine::GainPoint {
                frame,
                gain,
                step: false,
            };
            d.tracks[0].gain_points = [point(0, 1.), point(40_000, 0.5)].into();
            Ok(())
        })
    };
    ride(&mut w)?;
    w.studio.mode = tools::Mode::Shuffle;
    let to = at(&w, 0.1, 0);
    take(&mut w, "Anna", to)?;
    // Shuffle would move automation that was not there before.
    w.studio.run(Action::Undo(false))?;
    let before = doc(&w).clone();
    w.frame(button(to, false, Modifiers::NONE));
    w.frame(vec![]);
    assert_eq!(doc(&w), &before);
    assert!(w.studio.status.contains(CHANGED), "{}", w.studio.status);
    // The same while Spot asks.
    w.studio.mode = tools::Mode::Spot;
    drag(&mut w, "Anna", to)?;
    ride(&mut w)?;
    let ridden = doc(&w).clone();
    w.frame(key(Key::Enter));
    assert_eq!(doc(&w), &ridden);
    Ok(())
}
#[test]
fn a_mute_on_one_side_takes_a_pair_apart() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.rework("", |d, _, _| {
        for (n, t) in d.tracks.iter_mut().enumerate() {
            t.take = Some(Take {
                group: 9,
                lane: 0,
                side: 1 + n as u8,
            });
        }
        Ok([0].into())
    })?;
    let rows = |w: &mut Window| {
        w.studio.sync_list();
        w.studio.clip_list.rows.len()
    };
    assert_eq!(rows(&mut w), 1);
    w.studio.arrange("", |d| {
        d.tracks[0].clips[0].muted = true;
        Ok(())
    })?;
    assert_eq!(rows(&mut w), 2);
    Ok(())
}
#[test]
fn a_name_that_would_join_two_sides_is_refused() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.rework("", |d, _, _| {
        for (n, (t, name)) in d.tracks.iter_mut().zip(["Left", "Right"]).enumerate() {
            t.clips[0].props.name = Some(name.into());
            t.take = Some(Take {
                group: 9,
                lane: 0,
                side: 1 + n as u8,
            });
        }
        Ok([0].into())
    })?;
    assert_eq!(names(&w), ["Left", "Right"]);
    let before = doc(&w).clone();
    let left = before.tracks[0].clips[0].row();
    let named = |name: &str| vec![(left.clone(), name.into())];
    assert!(w.studio.rename_listed(named("Right")).is_err());
    assert_eq!(doc(&w), &before);
    w.studio.rename_listed(named("Other"))?;
    assert_eq!((chosen(&w), names(&w).len()), (vec!["Other"], 2));
    Ok(())
}
#[test]
fn letters_find_only_rows_that_show() -> Result<()> {
    let mut w = listed()?;
    let to = at(&w, 0.2, 0);
    drag(&mut w, "Anna", to)?;
    w.studio.clip_list_do(Do::ClearFind);
    w.studio.clip_list.find = "e".into();
    w.studio.picked();
    w.studio.selection = None;
    w.studio.cursor = 7;
    w.studio.board.focus = focus::Focus::Clips;
    // Anna is on a track, and out of sight in the list.
    w.frame(vec![Event::Text("a".into())]);
    assert!(chosen(&w).is_empty());
    assert_eq!((w.studio.selection, w.studio.cursor), (None, 7));
    w.studio.clip_list.find.clear();
    w.studio.board.typed = Default::default();
    w.frame(vec![Event::Text("a".into())]);
    assert_eq!(chosen(&w), ["Anna"]);
    assert_eq!(w.studio.selection, Some((0, 0)));
    assert_eq!(w.studio.listed_rows().len(), 1);
    Ok(())
}
#[test]
fn an_outline_ends_with_its_drag() -> Result<()> {
    let mut w = listed()?;
    w.studio.mode = tools::Mode::Grid;
    w.studio.grid = brotools_engine::midi::Grid::Quarter;
    let to = at(&w, 0.53, 0);
    for name in ["Anna", "Cleo"] {
        // Straight there, with no other place on the way.
        let from = spot(&mut w, name)?;
        w.frame(vec![Event::PointerMoved(from)]);
        w.frame(button(from, true, Modifiers::NONE));
        w.frame(vec![Event::PointerMoved(to)]);
        w.frame(vec![]);
        let frames = w.studio.held_clips.clips[0].0.frames;
        let outline = w.studio.held_clips.outline.clone().ok_or("no outline")?.1?;
        assert_eq!(outline[0].frames, frames, "{name}");
        w.frame(key(Key::Escape));
        w.frame(button(to, false, Modifiers::NONE));
        assert!(w.studio.held_clips.outline.is_none());
    }
    Ok(())
}
#[test]
fn an_outline_costs_no_copy_of_the_session() -> Result<()> {
    let mut w = listed()?;
    more(&mut w, 1)?;
    let clip = doc(&w).loose[0].clone();
    let mut d = doc(&w).clone();
    let part = |k: u64| Clip {
        start: k * 30_000,
        ..clip.clone()
    };
    d.tracks[2].clips = (0..20_000).map(part).collect();
    let held = w.studio.grip(vec![clip.clone()])?;
    let time = |work: &mut dyn FnMut(u64)| {
        let since = Instant::now();
        (0..40).for_each(work);
        since.elapsed()
    };
    let how = Laying::default();
    let copies = time(&mut |_| drop(std::hint::black_box(d.clone())));
    let outlines = time(&mut |n| {
        outline(&d, &held.clips, (Some(0), n * 100, how)).unwrap();
    });
    println!("40 outlines take {outlines:?}, and 40 copies {copies:?}");
    assert!(outlines < copies / 4, "{outlines:?} {copies:?}");
    // It is still what would really happen.
    for (onto, at) in [(Some(0), 500), (Some(2), 1_000), (None, 500), (Some(1), 0)] {
        for shuffle in [false, true] {
            let goal = (onto, at, Laying { shuffle, ..how });
            let real = drop_on(&mut d.clone(), &held.clips, goal);
            let shown = outline(&d, &held.clips, goal);
            let text = |e: Box<dyn std::error::Error>| e.to_string();
            let seats = |s: Vec<Seat>| {
                let parts = |s: &Seat| (s.at, s.frames, s.parts[0].0);
                s.iter().map(parts).collect::<Vec<_>>()
            };
            assert_eq!(
                shown.map(seats).map_err(text),
                real.map(seats).map_err(text)
            );
        }
    }
    Ok(())
}
#[test]
fn files_are_looked_at_again_by_themselves() -> Result<()> {
    let mut w = listed()?;
    w.frame(vec![]);
    let file = w.studio.path.with_file_name("both.wav");
    let offline = |w: &Window| {
        let rows = w.studio.clip_list.rows.iter();
        rows.filter(|s| s.channels.is_none()).count()
    };
    assert_eq!(offline(&w), 0);
    w.studio.clip_list_do(Do::All);
    std::fs::rename(&file, file.with_extension("away"))?;
    let since = Instant::now();
    while offline(&w) == 0 {
        assert!(since.elapsed().as_secs() < 15, "nobody looked");
        thread::sleep(Duration::from_millis(100));
        w.frame(vec![]);
    }
    // What was chosen stays, as it still shows.
    assert_eq!(chosen(&w).len(), 3);
    Ok(())
}

#[test]
fn a_missing_file_is_not_looked_for_while_drawing() -> Result<()> {
    let mut w = listed()?;
    w.frame(vec![]);
    let offline = |w: &Window| {
        let rows = w.studio.clip_list.rows.iter();
        rows.filter(|s| s.channels.is_none()).count()
    };
    assert_eq!(offline(&w), 0);
    // The thread said that this one is gone. It is there, so any look shows.
    let bin = &mut w.studio.clip_list;
    bin.watch = Some(thread::spawn(|| vec![("both.wav".into(), (None, None))]));
    while !bin.watch.as_ref().is_some_and(|t| t.is_finished()) {
        thread::sleep(Duration::from_millis(1));
    }
    bin.watched = Some(Instant::now() + Duration::from_secs(3_600));
    w.frame(vec![]);
    assert_eq!(offline(&w), 1);
    // Nor does an edit look for it.
    w.studio.arrange("", |d| {
        d.loose[0].gain = 0.5;
        Ok(())
    })?;
    w.frame(vec![]);
    assert_eq!(offline(&w), 1);
    // The thread tries it again.
    w.studio.clip_list.hurry = true;
    let since = Instant::now();
    while offline(&w) > 0 {
        assert!(since.elapsed().as_secs() < 15, "nobody looked");
        thread::sleep(Duration::from_millis(10));
        w.frame(vec![]);
    }
    Ok(())
}

#[test]
fn missing_audio_rows_refuse_the_entire_midi_copy() -> Result<()> {
    let mut w = listed()?;
    w.studio.sync_list();
    let row = doc(&w).loose[0].row();
    let mut absent = row.clone();
    absent.name = "A missing clip".into();
    w.studio.clip_list.chosen = [row, absent].into();
    w.studio.clip_list_do(Do::CopyMidi);
    assert!(
        w.studio.status.contains("rows changed"),
        "{}",
        w.studio.status
    );
    assert!(w.studio.board.dialog.is_none() && !w.studio.rendering());
    Ok(())
}
