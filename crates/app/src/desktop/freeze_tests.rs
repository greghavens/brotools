use super::super::tools::tests::Window;
use super::*;
use brotools_engine::{Group, plugins::Insert};
use egui::Event;
use std::time::Instant;

fn preset_row(w: &mut Window) -> bool {
    w.frame(vec![]);
    w.shapes(vec![])
        .iter()
        .any(|shape| matches!(shape,egui::Shape::Text(t) if t.galley.text()=="Presets"))
}
fn doc(w: &Window) -> &Session {
    w.studio.doc.as_ref().unwrap()
}
fn set<const N: usize>(all: [usize; N]) -> BTreeSet<usize> {
    all.into()
}
fn key(key: Button, modifiers: Modifiers) -> Vec<Event> {
    vec![Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }]
}
/// Let the render end. Returns what the status line says then.
fn wait(w: &mut Window) -> String {
    let since = Instant::now();
    while w.studio.freezer.job.is_some() {
        assert!(since.elapsed().as_secs() < 60, "the render hangs");
        thread::sleep(Duration::from_millis(5));
        w.frame(vec![]);
    }
    w.studio.status.clone()
}
fn frozen(w: &Window) -> Vec<bool> {
    let all = doc(w).tracks.iter();
    all.map(|t| t.frozen.is_some()).collect()
}

#[test]
fn a_frozen_track_plays_on_and_refuses_edits() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.rework("", |d, _, _| {
        for t in &mut d.tracks {
            t.inserts = vec![Insert::new("comp"), Insert::new("eq7")];
        }
        d.put_group(Group::new(1, "Both"), &set([0, 1]), None, false)?;
        Ok(set([0]))
    })?;
    let before = doc(&w).clone();
    w.studio.press_render(0, Press::UpTo(0));
    assert!(w.studio.taken());
    assert_eq!(wait(&mut w), "Frozen");
    assert_eq!(frozen(&w), [true, false]);
    assert!(w.studio.any_frozen() && !w.studio.taken());
    assert_eq!(w.studio.peaks[0].len(), doc(&w).tracks[0].sounding().len());
    // Its clips, and the plug-in that is in the audio, stay as they are.
    let held = doc(&w).clone();
    let edit = |d: &mut Session| d.tracks[0].clips[0].start += 5;
    let mut next = held.clone();
    edit(&mut next);
    let (path, pool) = (w.studio.path.clone(), w.studio.pool.clone());
    assert!(w.studio.refresh(next, path, pool).is_err());
    w.studio.selection = Some((0, 0));
    w.studio.action(Action::Delete);
    assert!(w.studio.status.starts_with("Error"), "{}", w.studio.status);
    let mut turned = held.tracks[1].inserts[0].clone();
    turned.bypass = true;
    let next = w.studio.doc.as_mut().unwrap();
    groups::set_insert(next, 1, 0, turned.clone());
    assert!(next.tracks[1].inserts[0].bypass && !next.tracks[0].inserts[0].bypass);
    w.studio.doc = Some(held.clone());
    w.studio.press_render(0, Press::Toggle);
    assert_eq!(w.studio.status, "Unfrozen");
    assert_eq!(doc(&w), &before);
    w.studio.action(Action::Undo(false));
    assert_eq!(doc(&w), &held);
    w.studio.action(Action::Undo(false));
    assert_eq!(doc(&w), &before);
    // Every track, but none that is hidden or inactive.
    w.studio.press_render(0, Press::Every);
    wait(&mut w);
    assert_eq!(frozen(&w), [true, true]);
    w.studio.press_render(1, Press::Every);
    assert_eq!(frozen(&w), [false, false]);
    w.studio.rework("", |d, _, _| {
        d.set_active(&set([1]), false)?;
        Ok(set([0]))
    })?;
    w.studio.press_render(0, Press::Every);
    wait(&mut w);
    assert_eq!(frozen(&w), [true, false]);
    Ok(())
}
#[test]
fn mixed_bus_offsets_require_a_current_explicit_choice() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.rework("", |d, _, _| {
        d.tracks[0].props.delay.offset = 100;
        for t in &mut d.tracks {
            t.routing.output = Some("Band".into());
        }
        d.tracks.push(Track::auxiliary("Band".into()));
        Ok(set([2]))
    })?;
    w.studio.choose(set([2]));
    let before = doc(&w).clone();
    w.studio.press_render(2, Press::Commit);
    w.frame(key(Button::Enter, Modifiers::NONE));
    w.frame(key(Button::Enter, Modifiers::NONE));
    assert!(w.studio.freezer.pending.is_some() && !w.studio.rendering());
    assert!(w.studio.freezer.pending.as_ref().unwrap().inputs.is_none());
    w.frame(key(Button::Escape, Modifiers::NONE));
    assert!(!w.studio.freezer.busy());
    assert_eq!(doc(&w), &before);
    let accept = |w: &mut Window, button: &str| {
        w.frame(vec![]);
        w.frame(vec![]);
        let at = w.word(button).expect("mixed offset warning");
        w.hit(at + vec2(5., 5.), egui::PointerButton::Primary);
    };
    w.studio.press_render(2, Press::Toggle);
    w.studio.choose(set([1]));
    accept(&mut w, "Freeze Anyway");
    assert!(!w.studio.freezer.busy());
    assert_eq!(doc(&w), &before);
    w.studio.choose(set([2]));
    w.studio.press_render(2, Press::Toggle);
    w.studio.choose(set([1]));
    accept(&mut w, "Freeze Inputs Instead");
    assert!(!w.studio.freezer.busy());
    assert_eq!(doc(&w), &before);
    w.studio.choose(set([2]));
    w.studio.press_render(2, Press::Toggle);
    assert_eq!(
        w.studio.freezer.pending.as_ref().unwrap().inputs,
        Some((2, vec![0, 1]))
    );
    accept(&mut w, "Freeze Inputs Instead");
    assert_eq!(wait(&mut w), "Frozen");
    assert_eq!(frozen(&w), [true, true, false]);
    w.studio.action(Action::Undo(false));
    assert_eq!(doc(&w), &before);
    w.studio.choose(set([2]));
    w.studio.press_render(2, Press::Toggle);
    accept(&mut w, "Freeze Anyway");
    assert_eq!(wait(&mut w), "Frozen");
    w.studio.press_render(2, Press::Toggle);
    assert_eq!(w.studio.status, "Unfrozen");
    assert_eq!(doc(&w), &before);
    Ok(())
}
#[test]
fn delayed_sends_offer_a_single_freeze_per_input_in_the_window() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.rework("", |d, _, _| {
        d.tracks[0].props.delay.offset = 100;
        d.tracks[1].props.delay.offset = -70;
        for (i, t) in d.tracks.iter_mut().enumerate() {
            t.routing.sends.push(brotools_engine::Send {
                bus: "Band".into(),
                gain: 0.7,
                pre_fader: i == 0,
                ..Default::default()
            });
        }
        d.tracks.push(Track::auxiliary("Band".into()));
        Ok(set([2]))
    })?;
    w.studio.choose(set([2]));
    let before = doc(&w).clone();
    w.studio.press_render(2, Press::Toggle);
    assert_eq!(
        w.studio
            .freezer
            .pending
            .as_ref()
            .and_then(|p| p.inputs.clone()),
        Some((2, vec![0, 1]))
    );
    w.frame(vec![]);
    w.frame(vec![]);
    let at = w.word("Freeze Inputs Instead").expect("mixed delay choice");
    w.hit(at + vec2(5., 5.), egui::PointerButton::Primary);
    assert_eq!(wait(&mut w), "Frozen");
    assert_eq!(frozen(&w), [true, true, false]);
    w.studio.action(Action::Undo(false));
    assert_eq!(doc(&w), &before);
    Ok(())
}
#[test]
fn commit_makes_new_tracks_from_the_dialog() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.choose(set([0]));
    let before = doc(&w).clone();
    w.frame(key(COMMIT.1, COMMIT.0));
    assert!(w.studio.freezer.open == Some(Dialog::Commit) && w.studio.taken());
    assert!(!preset_row(&mut w));
    w.frame(key(Button::Escape, Modifiers::NONE));
    assert!(!w.studio.freezer.busy());
    w.frame(key(COMMIT.1, COMMIT.0));
    // From Mute back to Make Inactive.
    w.frame(key(Button::ArrowLeft, Modifiers::COMMAND));
    w.frame(key(Button::Enter, Modifiers::NONE));
    assert_eq!(wait(&mut w), "Committed");
    let names = doc(&w).tracks.iter().map(|t| t.name.as_str());
    assert_eq!(names.collect::<Vec<_>>(), ["one", "one.cm", "two"]);
    assert!(!doc(&w).is_active(0) && doc(&w).is_active(1));
    assert_eq!(w.studio.chosen(), set([1]));
    w.studio.action(Action::Undo(false));
    assert_eq!(doc(&w), &before);
    Ok(())
}
#[test]
fn split_commit_is_an_explicit_single_undo() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.rework("", |d, _, _| {
        for track in &mut d.tracks {
            track.routing.output = Some("Bus".into());
        }
        d.tracks
            .push(brotools_engine::Track::auxiliary("Bus".into()));
        d.set_delay(
            0,
            brotools_engine::DelayProps {
                offset: 100,
                ..Default::default()
            },
        )?;
        Ok(set([2]))
    })?;
    w.studio.choose(set([2]));
    let before = doc(&w).clone();
    w.frame(key(COMMIT.1, COMMIT.0));
    assert_eq!(w.studio.freezer.split_count, Some(2));
    assert_eq!(w.studio.freezer.stereo_commit, None);
    assert!(!w.studio.freezer.split);
    w.studio.freezer.split = true;
    w.frame(key(Button::Escape, Modifiers::NONE));
    w.frame(key(COMMIT.1, COMMIT.0));
    assert!(!w.studio.freezer.split);
    w.studio.freezer.split = true;
    w.frame(key(Button::Enter, Modifiers::NONE));
    assert_eq!(wait(&mut w), "Committed");
    assert_eq!(w.studio.chosen(), set([3, 4]));
    w.studio.action(Action::Undo(false));
    assert_eq!(doc(&w), &before);
    Ok(())
}

#[test]
fn committing_delay_groups_leaves_the_selected_processor_live_until_undo() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.rework("", |d, _, _| {
        d.tracks[0].props.delay.offset = 100;
        for t in &mut d.tracks {
            t.routing.output = Some("Band".into());
        }
        let mut aux = Track::auxiliary("Band".into());
        aux.inserts.push(Insert::new("comp"));
        aux.routing.output = Some("Mix".into());
        d.tracks.push(aux);
        d.tracks.push(Track::auxiliary("Mix".into()));
        Ok(set([2]))
    })?;
    w.studio.choose(set([2]));
    let before = doc(&w).clone();
    w.frame(key(COMMIT.1, COMMIT.0));
    assert_eq!(w.studio.freezer.split_count, None);
    assert_eq!(w.studio.freezer.live_bus, Some((vec![0, 1], 2)));
    assert!(!w.studio.freezer.inputs);
    w.frame(vec![]);
    w.frame(vec![]);
    let at = w.word("Commit inputs · keep bus live (2 tracks)").unwrap();
    w.hit(at + vec2(5., 5.), egui::PointerButton::Primary);
    assert!(w.studio.freezer.inputs);
    w.frame(key(Button::Escape, Modifiers::NONE));
    w.frame(key(COMMIT.1, COMMIT.0));
    assert!(!w.studio.freezer.inputs);
    w.studio.freezer.inputs = true;
    w.frame(key(Button::Enter, Modifiers::NONE));
    assert_eq!(wait(&mut w), "Committed");
    assert_eq!(doc(&w).tracks[2], before.tracks[2]);
    assert_eq!(doc(&w).tracks[5], before.tracks[3]);
    assert_eq!(w.studio.chosen(), set([3, 4]));
    assert!(doc(&w).tracks[..2].iter().all(|t| t.props.inactive));
    w.studio.action(Action::Undo(false));
    assert_eq!(doc(&w), &before);

    w.studio.choose(set([2]));
    w.frame(key(COMMIT.1, COMMIT.0));
    assert_eq!(w.studio.freezer.live_bus, Some((vec![0, 1], 2)));
    w.studio.freezer.inputs = true;
    w.studio.doc.as_mut().unwrap().tracks[0].props.delay.offset = 0;
    let changed = doc(&w).clone();
    let folder = w.studio.path.parent().unwrap().join("Rendered Files");
    let files = || std::fs::read_dir(&folder).map_or(0, Iterator::count);
    let count = files();
    w.frame(key(Button::Enter, Modifiers::NONE));
    let status = wait(&mut w);
    assert!(status.contains("Bus inputs changed"), "{status}");
    assert_eq!(doc(&w), &changed);
    assert_eq!(files(), count);
    Ok(())
}

#[test]
fn bounce_writes_files_and_changes_nothing() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.choose(set([0, 1]));
    let before = doc(&w).clone();
    let done = w.studio.history.revision();
    w.frame(key(BOUNCE.1, BOUNCE.0));
    assert!(w.studio.freezer.open == Some(Dialog::Bounce));
    assert!(!preset_row(&mut w));
    w.studio.freezer.bounce.name = "Song".into();
    w.frame(key(Button::Enter, Modifiers::NONE));
    let status = wait(&mut w);
    assert!(status.starts_with("Bounced 2 files"), "{status}");
    let folder = w.studio.path.parent().unwrap().join("Bounced Files");
    for name in ["Song_one_1.wav", "Song_two_2.wav"] {
        assert!(folder.join(name).is_file(), "{name}");
    }
    assert_eq!((doc(&w), w.studio.history.revision()), (&before, done));
    Ok(())
}
#[test]
fn stereo_commit_requires_an_explicit_choice_and_keeps_the_delay_warning() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.rework("", |doc, _, _| {
        let mut bus = Track::auxiliary("Bed".into());
        bus.routing.wide = Some(brotools_engine::Layout::Five);
        bus.inserts.push(Insert::new("fold"));
        doc.tracks[0].props.delay.offset = 100;
        for track in &mut doc.tracks {
            track.routing.output = Some(bus.name.clone());
        }
        doc.tracks.push(bus);
        Ok(set([2]))
    })?;
    w.studio.choose(set([2]));
    let before = doc(&w).clone();
    w.frame(key(COMMIT.1, COMMIT.0));
    assert_eq!(w.studio.freezer.stereo_commit, Some(false));
    assert_eq!(w.studio.freezer.split_count, None);
    assert!(!w.studio.freezer.split);
    w.frame(vec![]);
    w.frame(vec![]);
    let at = w
        .word("Commit stereo output")
        .expect("stereo commit checkbox");
    w.hit(at + vec2(5., 5.), egui::PointerButton::Primary);
    assert_eq!(w.studio.freezer.stereo_commit, Some(true));
    w.frame(key(Button::Enter, Modifiers::NONE));
    assert!(w.studio.freezer.pending.is_some() && !w.studio.rendering());
    w.frame(vec![]);
    w.frame(vec![]);
    let at = w.word("Commit Anyway").expect("mixed offset warning");
    w.hit(at + vec2(5., 5.), egui::PointerButton::Primary);
    assert_eq!(wait(&mut w), "Committed");
    assert_eq!(w.studio.chosen(), set([3]));
    assert_eq!(doc(&w).tracks[3].name, "Bed.cm");
    w.studio.action(Action::Undo(false));
    assert_eq!(doc(&w), &before);
    w.studio.choose(set([2]));
    w.frame(key(COMMIT.1, COMMIT.0));
    assert_eq!(w.studio.freezer.stereo_commit, Some(false));
    Ok(())
}
#[test]
fn track_bounce_prints_the_final_down_mixer_as_stereo() -> Result<()> {
    use brotools_engine::{Layout, Surround, Track};
    for layout in [Layout::Five, Layout::Seven] {
        let mut w = Window::new()?;
        w.studio.rework("", |doc, _, _| {
            let mut bus = Track::auxiliary("Bed".into());
            bus.routing.wide = Some(layout);
            bus.inserts.push(Insert::new("fold"));
            if layout == Layout::Seven {
                bus.inserts[0].bypass = true;
                bus.inserts.push(Insert::new("width"));
            }
            doc.tracks[0].routing.output = Some(bus.name.clone());
            doc.tracks[0].props.surround = Some(Box::new(Surround {
                at: layout.speakers().last().unwrap().position().unwrap(),
                width: 0.,
                ..Default::default()
            }));
            doc.tracks.push(bus);
            Ok(set([2]))
        })?;
        w.studio.choose(set([2]));
        let before = doc(&w).clone();
        w.frame(key(BOUNCE.1, BOUNCE.0));
        assert!(w.studio.freezer.open == Some(Dialog::Bounce));
        assert_eq!(w.studio.freezer.bounce.tracks, set([2]));
        // The first modal frame sizes the dialog before egui paints it.
        w.frame(vec![]);
        let shown = w.shapes(vec![]);
        assert!(shown.iter().any(|s|matches!(s,egui::Shape::Text(t) if t.galley.text().contains("final active Down Mixer"))));
        w.frame(key(Button::Enter, Modifiers::NONE));
        let status = wait(&mut w);
        assert!(status.starts_with("Bounced"), "{status}");
        let file = w
            .studio
            .path
            .parent()
            .unwrap()
            .join("Bounced Files/Bed.wav");
        let wave = hound::WavReader::open(&file)?;
        assert_eq!((wave.spec().channels, wave.duration()), (2, 48000));
        assert_eq!(&before, doc(&w));
    }
    Ok(())
}
#[test]
fn the_mix_is_bounced_from_the_sources_in_the_dialog() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.rework("", |d, _, _| {
        d.tracks.push(Track::auxiliary("Room".into()));
        d.tracks[0].routing.sends.push(brotools_engine::Send {
            bus: "Room".into(),
            gain: 1.,
            ..Default::default()
        });
        Ok(set([0]))
    })?;
    let before = doc(&w).clone();
    let done = w.studio.history.revision();
    let open = key(Button::B, Modifiers::COMMAND | Modifiers::ALT);
    w.frame(open.clone());
    assert!(w.studio.freezer.open == Some(Dialog::Mix));
    assert!(preset_row(&mut w));
    let named = |w: &Window| {
        let all = w.studio.freezer.sources.iter();
        all.map(|s| s.1.clone()).collect::<Vec<_>>()
    };
    assert_eq!(named(&w), ["Master"]);
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("preferences.json");
    w.studio.preferences.file = Some(file.clone());
    w.studio.freezer.mix.stems = true;
    w.frame(vec![]);
    w.frame(vec![]);
    let pos = w
        .shapes(vec![])
        .iter()
        .rev()
        .find_map(|s| match s {
            egui::Shape::Text(t) if t.galley.text() == "5" => Some(t.pos + vec2(3., 5.)),
            _ => None,
        })
        .ok_or("missing fifth bounce slot")?;
    let modifiers = Modifiers::COMMAND;
    for pressed in [true, false] {
        w.run(
            vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers,
                },
            ],
            modifiers,
        );
    }
    let mut saved = preferences::Preferences {
        file: Some(file),
        ..Default::default()
    };
    saved.load(&mut Default::default(), &mut false, &mut Default::default());
    assert!(saved.bounce[4].is_some());
    w.studio.preferences.bounce = saved.bounce;
    w.studio.freezer.mix.stems = false;
    w.frame(key(Button::Num5, start::START));
    assert!(w.studio.freezer.mix.stems);
    w.studio.freezer.mix.stems = false;
    // The dialog needs some frames to find its size.
    w.frame(vec![]);
    w.frame(vec![]);
    // Texts behind the dialog are drawn before it.
    let all = w.shapes(vec![]);
    let plus = all.iter().rev().find_map(|s| match s {
        egui::Shape::Text(t) if t.galley.text() == "+" => Some(t.pos + vec2(3., 5.)),
        _ => None,
    });
    w.click(plus.ok_or("no button for another source")?);
    assert_eq!(named(&w), ["Master", "Room"]);
    w.studio.freezer.mix.name = "Song".into();
    w.frame(key(Button::Enter, Modifiers::NONE));
    let status = wait(&mut w);
    assert!(status.starts_with("Bounced 2 files"), "{status}");
    let folder = w.studio.path.parent().unwrap().join("Bounced Files");
    for name in ["Song_Master_1.wav", "Song_Room_2.wav"] {
        assert!(folder.join(name).is_file(), "{name}");
    }
    assert_eq!((doc(&w), w.studio.history.revision()), (&before, done));
    // The bus is found again in another place, and left out once it is gone.
    w.studio.rework("", |d, _, _| {
        d.tracks.swap(1, 2);
        Ok(set([0]))
    })?;
    w.frame(open.clone());
    assert!(w.studio.freezer.sources[1].0 == MixSource::Bus(1));
    w.frame(key(Button::Escape, Modifiers::NONE));
    assert!(!w.studio.freezer.busy());
    // The name lets go of the keyboard.
    w.frame(vec![]);
    w.studio.rework("", |d, _, _| {
        d.tracks[0].routing.sends.clear();
        d.tracks.remove(1);
        Ok(set([0]))
    })?;
    w.frame(open.clone());
    assert!(w.studio.freezer.open == Some(Dialog::Mix));
    assert_eq!(named(&w), ["Master"]);
    assert_eq!(w.studio.freezer.mix.name, "Song");
    // Another session begins with its own name.
    w.frame(key(Button::Escape, Modifiers::NONE));
    w.frame(vec![]);
    w.studio.freezer.sources.clear();
    w.studio.path.set_file_name("Other.brotools");
    w.frame(open);
    assert_eq!(w.studio.freezer.mix.name, "Other");
    Ok(())
}
#[test]
fn a_cancelled_render_leaves_no_file_behind() -> Result<()> {
    let mut w = Window::new()?;
    let before = doc(&w).clone();
    let folder = w.studio.path.parent().unwrap().join("Rendered Files");
    w.studio.press_render(0, Press::Toggle);
    if let Some(job) = &w.studio.freezer.job {
        job.watch.cancel();
    }
    let status = wait(&mut w);
    // A quick render can end before it hears of it.
    if status == "Freeze cancelled" {
        assert_eq!(doc(&w), &before);
        let left = std::fs::read_dir(&folder).map_or(0, Iterator::count);
        assert_eq!(left, 0);
    }
    // Closing the program in the middle waits for the worker as well.
    w.studio.press_render(1, Press::Toggle);
    w.studio.freezer.job = None;
    let kept = usize::from(frozen(&w)[0]);
    let left = std::fs::read_dir(&folder).map_or(0, Iterator::count);
    assert_eq!(left, kept);
    Ok(())
}
#[test]
fn a_session_without_a_file_is_saved_first() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.path = PathBuf::new();
    w.studio.press_render(0, Press::Toggle);
    assert!(w.studio.status.contains("save the session first"));
    assert!(w.studio.freezer.job.is_none());
    Ok(())
}
/// Start a freeze of the first track and let the worker finish unnoticed.
fn finished(w: &mut Window) -> Vec<PathBuf> {
    w.studio.press_render(0, Press::Toggle);
    let since = Instant::now();
    let job = w.studio.freezer.job.as_ref().unwrap();
    while !job.worker.as_ref().unwrap().is_finished() {
        assert!(since.elapsed().as_secs() < 60, "the render hangs");
        thread::sleep(Duration::from_millis(5));
    }
    let folder = w.studio.path.parent().unwrap().join("Rendered Files");
    let files = std::fs::read_dir(folder).unwrap();
    files.map(|f| f.unwrap().path()).collect()
}
#[test]
fn cancel_counts_until_the_result_is_taken() -> Result<()> {
    let mut w = Window::new()?;
    let before = doc(&w).clone();
    let files = finished(&mut w);
    assert!(!files.is_empty() && files.iter().all(|f| f.is_file()));
    w.studio.freezer.job.as_ref().unwrap().watch.cancel();
    assert_eq!(wait(&mut w), "Freeze cancelled");
    assert_eq!((doc(&w), w.studio.history.done()), (&before, 0));
    assert!(files.iter().all(|f| !f.exists()));
    Ok(())
}
#[test]
fn a_refused_result_leaves_the_files_of_others() -> Result<()> {
    let mut w = Window::new()?;
    let files = finished(&mut w);
    std::fs::remove_file(&files[0])?;
    std::fs::write(&files[0], b"theirs")?;
    w.studio.doc.as_mut().unwrap().tracks[1].mute = true;
    let status = wait(&mut w);
    assert!(status.contains("the session changed"), "{status}");
    assert!(status.contains("stays"), "{status}");
    assert_eq!(std::fs::read(&files[0])?, b"theirs");
    Ok(())
}
#[test]
fn the_selection_freezes_alone_and_decides_by_itself() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.choose(set([1]));
    w.studio.press_render(0, Press::Selected);
    assert_eq!(wait(&mut w), "Frozen");
    assert_eq!(frozen(&w), [false, true]);
    // The clicked track is not frozen, but the selected one is.
    w.studio.choose(set([1]));
    w.studio.press_render(0, Press::Selected);
    assert_eq!(wait(&mut w), "Unfrozen");
    assert_eq!(frozen(&w), [false, false]);
    Ok(())
}
#[test]
fn all_tracks_means_the_takes_that_play() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.rework("", |d, _, _| {
        d.duplicate_take(0)?;
        let lane = d.tracks.iter().position(|t| t.mute).unwrap();
        d.select_take(lane)?;
        Ok(set([0]))
    })?;
    let tracks = doc(&w).tracks.iter();
    let plays = tracks.map(|t| !t.mute).collect::<Vec<_>>();
    assert_eq!(plays.iter().filter(|p| **p).count(), 2);
    w.studio.press_render(1, Press::Every);
    assert_eq!(wait(&mut w), "Frozen");
    assert_eq!(frozen(&w), plays);
    // A mute of the whole track changes nothing about that.
    let every = w.studio.every_track(Kinds::ALL, true);
    w.studio.rework("", |d, _, _| {
        d.set_mute(
            d.tracks
                .iter()
                .position(|t| t.take.is_some() && !t.mute)
                .unwrap(),
            true,
        )?;
        Ok(set([0]))
    })?;
    assert_eq!(w.studio.every_track(Kinds::ALL, true), every);
    w.studio.rework("", |d, _, _| {
        d.set_mutes(false);
        Ok(set([0]))
    })?;
    // One that no longer plays keeps the light on, and is reached by it.
    w.studio.rework("", |d, _, _| {
        d.select_take(0)?;
        Ok(set([0]))
    })?;
    assert!(w.studio.any_frozen());
    let every = w.studio.every_track(Kinds::ALL, false);
    w.studio.freeze(&every, false)?;
    assert!(!w.studio.any_frozen());
    Ok(())
}
#[test]
fn cancel_comes_before_a_result_of_the_same_frame() -> Result<()> {
    let mut w = Window::new()?;
    let before = doc(&w).clone();
    let files = finished(&mut w);
    w.frame(key(Button::Escape, Modifiers::NONE));
    assert_eq!(w.studio.status, "Freeze cancelled");
    assert_eq!(doc(&w), &before);
    assert!(files.iter().all(|f| !f.exists()));
    Ok(())
}

#[test]
fn a_bounce_goes_to_the_clip_list_and_from_there_to_a_track() -> Result<()> {
    let mut w = Window::new()?;
    let before = doc(&w).clone();
    let open = key(Button::B, Modifiers::COMMAND | Modifiers::ALT);
    w.frame(open);
    w.frame(vec![]);
    w.frame(vec![]);
    let inside = vec2(3., 5.);
    let option = w.word("Import After Bounce").ok_or("no option")? + inside;
    w.hit(option, egui::PointerButton::Primary);
    assert!(w.studio.freezer.import);
    w.studio.freezer.mix.name = "Whole".into();
    w.frame(key(Button::Enter, Modifiers::NONE));
    let status = wait(&mut w);
    assert!(status.ends_with("in the Clip List"), "{status}");
    assert_eq!(doc(&w).loose.len(), 1);
    assert_eq!(doc(&w).tracks, before.tracks);
    // The row leads nowhere yet, but can be dragged onto a track.
    w.list = true;
    w.frame(vec![]);
    w.frame(vec![]);
    let row = w.word("Whole").ok_or("not in the list")? + inside;
    w.hit(row, egui::PointerButton::Primary);
    assert_eq!(w.studio.selection, None);
    let count = doc(&w).tracks[1].clips.len();
    let to = w.at(0.5, 1, 0.7);
    let button = |pos, pressed| {
        vec![Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        }]
    };
    w.frame(vec![Event::PointerMoved(row)]);
    w.frame(button(row, true));
    for n in 1..=4 {
        let at = row + (to - row) * (n as f32 / 4.);
        w.frame(vec![Event::PointerMoved(at)]);
    }
    assert!(!w.studio.held_clips.is_empty());
    assert_eq!(doc(&w).tracks, before.tracks);
    w.frame(button(to, false));
    w.frame(vec![]);
    assert!(w.studio.held_clips.is_empty());
    let own = |t: &Track| {
        let mut own = t.clips.iter();
        own.any(|c| c.media.ends_with("Whole.wav"))
    };
    assert!(own(&doc(&w).tracks[1]), "{}", w.studio.status);
    assert!(doc(&w).tracks[1].clips.len() >= count);
    // It stays in the list, and each step can be taken back.
    assert_eq!(doc(&w).loose.len(), 1);
    w.studio.action(Action::Undo(false));
    assert!(!own(&doc(&w).tracks[1]) && doc(&w).loose.len() == 1);
    w.studio.action(Action::Undo(false));
    assert_eq!(doc(&w), &before);
    // Let go elsewhere, it goes nowhere.
    w.studio.held_clips = w.studio.grip(vec![before.tracks[0].clips[0].clone()])?;
    let away = pos2(2., 2.);
    w.frame(vec![Event::PointerMoved(away)]);
    w.frame(button(away, false));
    w.frame(vec![]);
    assert!(w.studio.held_clips.is_empty());
    assert_eq!(doc(&w), &before);
    Ok(())
}

/// A window with a finished sound of its own in the Clip List.
fn with_loose() -> Result<Window> {
    let mut w = Window::new()?;
    let mut clip = doc(&w).tracks[0].clips[0].clone();
    clip.props.name = Some("Zebra".into());
    w.studio.arrange("", |d| {
        d.loose.push(clip);
        Ok(())
    })?;
    w.list = true;
    w.frame(vec![]);
    w.frame(vec![]);
    Ok(w)
}
fn button(pos: egui::Pos2, pressed: bool) -> Vec<Event> {
    vec![Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    }]
}
#[test]
fn a_clip_let_go_outside_the_edit_window_goes_nowhere() -> Result<()> {
    let mut w = with_loose()?;
    let before = doc(&w).clone();
    let row = w.word("Zebra").ok_or("not in the list")? + vec2(3., 5.);
    let to = w.at(0.5, 1, 0.7);
    w.frame(vec![Event::PointerMoved(row)]);
    w.frame(button(row, true));
    w.frame(vec![Event::PointerMoved(row.lerp(to, 0.5))]);
    w.frame(vec![Event::PointerMoved(to)]);
    assert!(!w.studio.held_clips.is_empty());
    // The Mix window takes over while the button is down.
    w.studio.view = mix::View::Mix;
    w.frame(vec![]);
    w.frame(button(to, false));
    w.studio.view = mix::View::Edit;
    w.frame(vec![Event::PointerMoved(to)]);
    assert!(w.studio.held_clips.is_empty());
    assert_eq!(doc(&w), &before);
    // The mouse can also be gone when the button comes up.
    w.studio.held_clips = w.studio.grip(vec![before.loose[0].clone()])?;
    w.frame(vec![Event::PointerGone]);
    w.frame(vec![Event::PointerMoved(to)]);
    assert!(w.studio.held_clips.is_empty());
    assert_eq!(doc(&w), &before);
    Ok(())
}
#[test]
fn a_row_of_the_list_stands_for_the_whole_recording() -> Result<()> {
    let mut w = with_loose()?;
    let row = w.word("Zebra").ok_or("not in the list")? + vec2(3., 5.);
    // A trimmed copy on a track has the same name.
    let mut short = doc(&w).loose[0].clone();
    short.frames /= 2;
    w.studio.arrange("", |d| {
        short.start = d.tracks[0]
            .clips
            .iter()
            .map(|c| c.start + c.frames)
            .max()
            .unwrap_or(0);
        d.tracks[0].clips.push(short);
        Ok(())
    })?;
    w.frame(vec![]);
    w.frame(vec![Event::PointerMoved(row)]);
    w.frame(button(row, true));
    w.frame(vec![Event::PointerMoved(row - vec2(0., 40.))]);
    let [(held, false)] = &w.studio.held_clips.clips[..] else {
        panic!("not one mono clip")
    };
    assert_eq!(*held, doc(&w).loose[0]);
    Ok(())
}
#[test]
fn the_keyboard_finds_a_clip_without_a_track() -> Result<()> {
    let mut w = with_loose()?;
    w.studio.board.focus = focus::Focus::Clips;
    w.frame(vec![Event::Text("zeb".into())]);
    let sought = w.studio.board.sought.clone().ok_or("not found")?;
    assert_eq!(sought.0.media, doc(&w).loose[0].media);
    assert_eq!(w.studio.selection, None);
    // Shown once, the list can be scrolled again.
    w.frame(vec![]);
    assert!(w.studio.board.sought.as_ref().is_some_and(|s| !s.1));
    w.studio.picked();
    assert!(w.studio.board.sought.is_none());
    Ok(())
}
#[test]
fn a_clip_lands_where_the_button_came_up() -> Result<()> {
    let mut w = with_loose()?;
    let before = doc(&w).clone();
    let row = w.word("Zebra").ok_or("not in the list")? + vec2(3., 5.);
    let to = w.at(0.5, 1, 0.7);
    w.frame(vec![Event::PointerMoved(row)]);
    w.frame(button(row, true));
    w.frame(vec![Event::PointerMoved(row.lerp(to, 0.5))]);
    assert!(!w.studio.held_clips.is_empty());
    // Let go outside, and over the track before the next picture.
    let mut events = button(row, false);
    events.push(Event::PointerMoved(to));
    w.frame(events);
    w.frame(vec![]);
    assert!(w.studio.held_clips.is_empty());
    assert_eq!(doc(&w), &before);
    Ok(())
}
#[test]
fn a_clip_is_placed_on_a_track_and_not_on_its_lanes() -> Result<()> {
    let mut w = with_loose()?;
    w.studio.do_lanes(0, auto_lanes::Do::Toggle);
    w.frame(vec![]);
    let before = doc(&w).clone();
    let high = w.studio.auto_lanes.high(0);
    assert!(high > 0.);
    // The middle of the lane of the first track, then the second track below it.
    let lane = w.at(0.5, 0, 1.) + vec2(0., high / 2.);
    let track = w.at(0.5, 1, 0.7) + vec2(0., high);
    for (to, placed) in [(lane, 0), (track, 1)] {
        let row = w.word("Zebra").ok_or("not in the list")? + vec2(3., 5.);
        w.frame(vec![Event::PointerMoved(row)]);
        w.frame(button(row, true));
        w.frame(vec![Event::PointerMoved(row.lerp(to, 0.5))]);
        assert!(!w.studio.held_clips.is_empty());
        w.frame(vec![Event::PointerMoved(to)]);
        w.frame(button(to, false));
        w.frame(vec![]);
        assert!(w.studio.held_clips.is_empty());
        let media = &before.loose[0].media;
        let on = |i: usize| {
            let own = doc(&w).tracks[i].clips.iter();
            own.filter(|c| c.media == *media).count()
        };
        let was = |i: usize| {
            let own = before.tracks[i].clips.iter();
            own.filter(|c| c.media == *media).count()
        };
        assert_eq!(on(0), was(0));
        assert_eq!(on(1), was(1) + placed);
    }
    Ok(())
}
#[test]
fn a_side_on_its_own_stays_one_side() -> Result<()> {
    let w = with_loose()?;
    let mut doc = doc(&w).clone();
    let side = |channel| {
        let mut clip = doc.loose[0].clone();
        clip.props.channel = Some(channel);
        clip
    };
    let clips = [side(0), side(1)];
    for (track, clip) in doc.tracks.iter_mut().zip(clips) {
        track.clips = vec![clip];
    }
    doc.loose.clear();
    let row = |doc: &Session| {
        let mut list = doc.clip_list().into_values();
        let own = list.find(|l| l.spots.contains(&(0, 0)));
        own.unwrap().clip.into_owned()
    };
    assert_eq!(doc.linked([0]).len(), 1);
    assert_eq!(row(&doc).props.channel, Some(0));
    // Linked sides are one sound.
    for (i, track) in doc.tracks[..2].iter_mut().enumerate() {
        track.take = Some(brotools_engine::Take {
            group: 900,
            lane: 0,
            side: 1 + i as u8,
        });
    }
    assert_eq!(doc.linked([0]).len(), 2);
    assert_eq!(row(&doc).props.channel, None);
    Ok(())
}
#[test]
fn a_far_row_is_scrolled_to_and_told_from_its_twin() -> Result<()> {
    let mut w = with_loose()?;
    w.studio.arrange("", |d| {
        // The same recording under a name that comes first.
        let mut twin = d.loose[0].clone();
        twin.props.name = Some("Alpha".into());
        twin.start = 1 << 24;
        d.tracks[0].clips.push(twin);
        for n in 0..150 {
            let mut clip = d.loose[0].clone();
            clip.props.name = Some(format!("Middle {n:03}"));
            d.loose.push(clip);
        }
        Ok(())
    })?;
    w.studio.board.focus = focus::Focus::Clips;
    for (typed, name) in [("zeb", "Zebra"), ("middle 100", "Middle 100")] {
        w.studio.board.typed = Default::default();
        w.frame(vec![Event::Text(typed.into())]);
        w.frame(vec![]);
        w.frame(vec![]);
        assert!(w.word(name).is_some(), "{name} is out of sight");
    }
    Ok(())
}
/// At the pace of a device the files are the same as offline, and it is heard meanwhile.
#[test]
fn a_bounce_in_real_time_is_the_same_to_the_sample() -> Result<()> {
    use super::hear::tests::Room;
    let mut room = Room::new()?;
    let studio = &mut room.studio;
    let doc = studio.doc.as_mut().unwrap();
    doc.tracks[0].inserts.push(Insert::new("moddelay"));
    doc.tracks[1].inserts.push(Insert::new("limiter"));
    doc.tracks[0].gain = 0.5;
    let mut bus = Track::auxiliary("Bus".into());
    bus.gain = 0.5;
    doc.tracks.push(bus);
    doc.tracks[0].routing.output = Some("Bus".into());
    let folder = studio.path.with_file_name("Files");
    let mut write = |name: &str, offline, stems, range| -> Result<Vec<Vec<u8>>> {
        room.studio.ask_mix();
        let freezer = &mut room.studio.freezer;
        freezer.sources.clone_from(&freezer.offered);
        (freezer.offline, freezer.mix.stems) = (offline, stems);
        (freezer.mix.name, freezer.place) = (name.into(), Place::Folder);
        freezer.folder.clone_from(&folder);
        room.studio.span = None;
        if let Some((from, to)) = range {
            let mut span = tools::Span::new(0, from);
            span.extend(0, to);
            room.studio.span = Some(span);
        }
        let enter = egui::Event::Key {
            key: Button::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        let (mut loudest, ctx) = (0f32, egui::Context::default());
        let mut events = vec![enter];
        while room.studio.freezer.busy() {
            let input = egui::RawInput {
                events: std::mem::take(&mut events),
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| room.studio.freezer_window(ctx));
            let out = room.step(4);
            loudest = out.iter().fold(loudest, |a, x| a.max(x.abs()));
            thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(loudest > 0., !offline, "{name}: {}", room.studio.status);
        let mut all = std::fs::read_dir(&folder)?
            .map(|f| Ok(f?.path()))
            .collect::<Result<Vec<_>>>()?;
        all.retain(|p| p.file_name().unwrap().to_string_lossy().starts_with(name));
        all.sort();
        assert!(!all.is_empty(), "{}", room.studio.status);
        all.iter().map(|p| Ok(std::fs::read(p)?)).collect()
    };
    for (n, (stems, range)) in [(false, None), (true, None), (false, Some((10_001, 30_003)))]
        .into_iter()
        .enumerate()
    {
        let whole = write(&format!("a{n}"), true, stems, range)?;
        let heard = write(&format!("b{n}"), false, stems, range)?;
        assert_eq!(whole.len(), heard.len());
        assert!(whole == heard, "{stems} {range:?}");
    }
    Ok(())
}
/// The Timeline selection says what is bounced, and how long a stretched edit is.
#[test]
fn files_and_stretched_edits_go_by_the_timeline_selection() -> Result<()> {
    let mut w = Window::new()?;
    let span = |range: std::ops::Range<u64>| tools::Span::over(0..=0, &range);
    w.studio.mark(span(10_000..22_000))?;
    w.studio.turn_link();
    w.studio.mark(span(6_000..30_000))?;
    w.studio.units = rulers::Units::Samples;
    w.studio.ask_mix();
    w.frame(vec![]);
    w.frame(vec![]);
    assert!(w.word("10000 to 22000").is_some());
    w.studio.freezer.mix.name = "Part".into();
    w.frame(key(Button::Enter, Modifiers::NONE));
    let status = wait(&mut w);
    let folder = w.studio.path.with_file_name("Bounced Files");
    let file =
        hound::WavReader::open(folder.join("Part.wav")).map_err(|e| format!("{status} {e}"))?;
    assert_eq!(file.duration(), 12_000);
    // Two clips in the edit, each half as long in its place. What lies around them stays.
    w.studio.rework("", |d, _, _| {
        d.separate_range(&set([0]), 12_000..30_000)?;
        Ok(set([0]))
    })?;
    w.studio.mark(span(6_000..30_000))?;
    let (before, steps) = (doc(&w).clone(), w.studio.history.done());
    let places = |w: &Window| {
        let clips = doc(w).tracks[0].clips.iter();
        let mut all = clips.map(|c| (c.start, c.frames)).collect::<Vec<_>>();
        all.sort_unstable();
        all
    };
    w.studio.fit_to_timeline();
    let status = wait(&mut w);
    let fitted = [(0, 6_000), (6_000, 3_000), (9_000, 9_000), (30_000, 18_000)];
    assert_eq!(places(&w), fitted, "{status}");
    assert_eq!(w.studio.time_range(), Some(6_000..18_000));
    assert_eq!(w.studio.history.done(), steps + 1);
    w.studio.action(Action::Undo(false));
    assert!(doc(&w).tracks == before.tracks);
    // Longer, it takes the place of what comes behind it.
    w.studio.mark(span(6_000..12_000))?;
    w.studio.fit_to_timeline();
    let status = wait(&mut w);
    let fitted = [
        (0, 6_000),
        (6_000, 12_000),
        (18_000, 12_000),
        (30_000, 18_000),
    ];
    assert_eq!(places(&w), fitted, "{status}");
    Ok(())
}

#[test]
fn audio_to_midi_dialog_preserves_sources_and_undo() -> Result<()> {
    let mut w = Window::new()?;
    let path = w.studio.path.with_file_name("extract.brotools");
    let wav = path.with_extension("wav");
    let mut writer = hound::WavWriter::create(
        &wav,
        hound::WavSpec {
            channels: 1,
            sample_rate: 48000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )?;
    for n in 0..12000 {
        writer.write_sample(
            ((n as f32 * std::f32::consts::TAU * 440. / 48000.).sin() * 15000.) as i16,
        )?;
    }
    writer.finalize()?;
    let mut next = Session::stems(&path, &[wav])?;
    let mut muted = next.tracks[0].clone();
    muted.name = "Muted".into();
    muted.clips[0].muted = true;
    muted.props.mark = Default::default();
    next.tracks.push(muted);
    next.save_new(&path)?;
    w.studio.run(Action::Open(path))?;
    let before = doc(&w).clone();
    w.studio.choose(set([0, 1]));
    w.studio.track_do(Do::Extract);
    w.frame(key(Button::Enter, Modifiers::NONE));
    let refusal = wait(&mut w);
    assert!(refusal.contains("Muted"), "{refusal}");
    assert_eq!(doc(&w), &before);
    w.studio.choose(set([0]));
    w.studio.track_do_on(0, Do::Extract);
    assert!(matches!(
        w.studio.board.dialog,
        Some(board::Dialog::Extract(_))
    ));
    w.frame(key(Button::Enter, Modifiers::NONE));
    assert_eq!(wait(&mut w), "Extracted MIDI");
    assert_eq!(w.studio.chosen(), set([1]));
    assert_eq!(w.studio.score.notes[1][0].key, 69);
    assert_eq!(doc(&w).tracks[0], before.tracks[0]);
    w.studio.action(Action::Undo(false));
    assert_eq!(doc(&w), &before);

    w.frame(vec![]);
    w.frame(vec![]);
    w.hit(w.at(0.15, 0, 0.5), egui::PointerButton::Secondary);
    w.frame(vec![]);
    let copy = w
        .word(board::COPY_MIDI)
        .ok_or("no clip context menu after release")?;
    w.hit(copy + vec2(5., 5.), egui::PointerButton::Primary);
    assert!(matches!(
        w.studio.board.dialog,
        Some(board::Dialog::CopyMidi(..))
    ));
    w.frame(key(Button::Enter, Modifiers::NONE));
    assert_eq!(wait(&mut w), "Copied 1 MIDI notes");
    assert_eq!(doc(&w), &before);
    w.studio.copy_notes_from_audio(
        vec![before.tracks[0].clips[0].clone()],
        brotools_engine::Extraction::Percussive(36),
    )?;
    w.studio.freezer.job.as_ref().unwrap().watch.cancel();
    assert!(wait(&mut w).contains("cancelled"));
    w.studio.add_midi(None)?;
    let empty = doc(&w).clone();
    w.studio.choose(set([2]));
    w.studio.cursor = 24_000;
    w.studio.paste_notes()?;
    let note = &w.studio.score.notes[2][0];
    assert_eq!((note.key, note.start, note.stop), (69, 24000, 36000));
    w.studio.action(Action::Undo(false));
    assert_eq!(doc(&w), &empty);
    w.studio.clip_list_do(clip_list::Do::All);
    w.studio.clip_list_do(clip_list::Do::CopyMidi);
    assert!(matches!(
        w.studio.board.dialog,
        Some(board::Dialog::CopyMidi(..))
    ));
    w.frame(key(Button::Enter, Modifiers::NONE));
    let status = wait(&mut w);
    assert!(status.starts_with("Copied "), "{status}");
    assert_eq!(doc(&w), &empty);
    Ok(())
}
