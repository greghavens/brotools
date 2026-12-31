use super::super::{hear::tests::Room, tools::tests::Window};
use super::*;
use board::Do;
use brotools_engine::Group;
use egui::Event;

fn doc(studio: &Studio) -> &Session {
    studio.doc.as_ref().unwrap()
}
/// The tracks the user sees.
fn rows(studio: &Studio) -> Vec<&str> {
    let all = doc(studio).tracks.iter().filter(|t| !t.props.aside);
    all.map(|t| t.name.as_str()).collect()
}
fn act(studio: &mut Studio, act: Act) {
    studio.track_do(Do::Playlist(act));
    let status = &studio.status;
    assert!(!status.starts_with("Error"), "{status}");
}
fn show(studio: &mut Studio, track: usize, name: &str) {
    let all = doc(studio).playlists(track).into_iter();
    let lane = all.filter(|l| l.name == name).map(|l| l.lane).next();
    studio.track_do_on(track, Do::Playlist(Act::Show(lane.unwrap())));
}
fn key(key: Key, modifiers: Modifiers) -> Vec<Event> {
    vec![Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }]
}
const NEW: Act = Act::Name { copy: false };
const COPY: Act = Act::Name { copy: true };

#[test]
fn the_dialogs_name_and_delete_playlists() -> Result<()> {
    let mut w = Window::new()?;
    let before = doc(&w.studio).clone();
    w.studio.pick_clip(1, 0);
    let time = before.tracks[1].clips[0].span();
    act(&mut w.studio, NEW);
    w.frame(vec![]);
    w.frame(key(Key::Enter, Modifiers::NONE));
    assert_eq!(rows(&w.studio), ["one", "two.01"]);
    assert_eq!(w.studio.status, "New playlist");
    // The clip is gone from sight. Its time stays selected on the track.
    assert_eq!(w.studio.selection, None);
    let span = w.studio.span.clone().unwrap();
    assert_eq!((span.tracks(), span.range()), (1..=1, time));
    assert_eq!(w.studio.chosen(), BTreeSet::from([1]));
    w.studio.action(Action::Undo(false));
    assert_eq!(doc(&w.studio), &before);
    w.studio.action(Action::Undo(true));
    assert_eq!(rows(&w.studio), ["one", "two.01"]);
    // A name of one's own, and one that is in use.
    w.studio.pick(1);
    act(&mut w.studio, COPY);
    let typed = |w: &mut Window, name: &str| match &mut w.studio.board.dialog {
        Some(board::Dialog::Playlist(naming)) => naming.name = name.into(),
        _ => panic!("no dialog"),
    };
    typed(&mut w, "one");
    w.frame(key(Key::Enter, Modifiers::NONE));
    assert!(w.studio.status.contains("the name one is taken"));
    typed(&mut w, "Verse");
    w.frame(key(Key::Enter, Modifiers::NONE));
    assert_eq!(rows(&w.studio), ["one", "Verse"]);
    show(&mut w.studio, 1, "two");
    assert_eq!(doc(&w.studio).tracks[1].clips, before.tracks[1].clips);
    // Escape leaves all as it is.
    act(&mut w.studio, NEW);
    w.frame(key(Key::Escape, Modifiers::NONE));
    assert!(w.studio.board.dialog.is_none());
    // Nothing is deleted before something is picked. This cannot be undone.
    act(&mut w.studio, Act::Unused);
    w.frame(key(Key::Enter, Modifiers::NONE));
    let Some(board::Dialog::Unused(unused)) = &mut w.studio.board.dialog else {
        panic!("no dialog");
    };
    let names = unused.rows.iter().map(|r| r.1.as_str());
    assert_eq!(names.collect::<Vec<_>>(), ["two.01", "Verse"]);
    unused.click(0, Modifiers::NONE);
    unused.click(1, Modifiers::SHIFT);
    assert_eq!(unused.picked.len(), 2);
    unused.click(0, Modifiers::COMMAND);
    w.frame(key(Key::Enter, Modifiers::NONE));
    let left = doc(&w.studio).playlists(1).into_iter().map(|l| l.name);
    assert_eq!(left.collect::<Vec<_>>(), ["two", "two.01"]);
    assert_eq!(w.studio.history.done(), 0);
    w.studio.action(Action::Undo(false));
    assert_eq!(rows(&w.studio), ["one", "two"]);
    assert!(w.studio.dirty());
    Ok(())
}

#[test]
fn keys_step_through_the_playlists_of_a_group() -> Result<()> {
    let mut w = Window::new()?;
    let all = BTreeSet::from([0, 1]);
    let next = w.studio.doc.as_mut().unwrap();
    let group = Group {
        id: 1,
        name: "Both".into(),
        edit: true,
        edit_on: true,
        ..next.group(0).unwrap()
    };
    next.put_group(group, &all, None, false)?;
    w.studio.pick(0);
    act(
        &mut w.studio,
        Act::Fresh {
            copy: false,
            every: false,
        },
    );
    assert_eq!(rows(&w.studio), ["one.01", "two.01"]);
    w.frame(key(Key::ArrowUp, Modifiers::SHIFT));
    assert_eq!(rows(&w.studio), ["one", "two"]);
    w.frame(key(Key::ArrowDown, Modifiers::SHIFT));
    assert_eq!(rows(&w.studio), ["one.01", "two.01"]);
    // One step for both tracks.
    w.studio.action(Action::Undo(false));
    assert_eq!(rows(&w.studio), ["one", "two"]);
    // Every track gets one, and only one.
    act(
        &mut w.studio,
        Act::Fresh {
            copy: true,
            every: true,
        },
    );
    assert_eq!(rows(&w.studio), ["one.02", "two.02"]);
    // The list of tracks and the solo of every track leave out what is aside.
    let studio = &mut w.studio;
    let doc = studio.doc.clone().unwrap();
    studio.solo.press(&doc, 0, solo::Press::Every);
    let on = (0..doc.tracks.len()).filter(|&i| studio.solo.has(i));
    assert_eq!(on.count(), 2);
    Ok(())
}

#[test]
fn a_playlist_changes_while_the_session_plays() -> Result<()> {
    let mut room = Room::new()?;
    room.play()?;
    room.step(20);
    let loud = |out: Vec<f32>| out.iter().fold(0f32, |m, x| m.max(x.abs()));
    let both = loud(room.step(1));
    assert!(both > 0.);
    let at = room.studio.cursor;
    for name in ["Backing", "Kick"] {
        let tracks = &doc(&room.studio).tracks;
        let own = tracks.iter().position(|t| t.name == name).unwrap();
        room.studio.pick(own);
        act(
            &mut room.studio,
            Act::Fresh {
                copy: false,
                every: false,
            },
        );
        assert!(room.studio.playback.is_some(), "{}", room.studio.status);
        room.step(20);
    }
    assert!(room.studio.cursor > at);
    // Both tracks show empty playlists now.
    assert!(loud(room.step(1)) < 1e-4);
    show(&mut room.studio, 0, "Backing");
    room.step(20);
    assert!(room.studio.playback.is_some() && loud(room.step(1)) > 0.);
    // Undo and redo stop playback, like those of any edit, and stay in step.
    let shown = doc(&room.studio).clone();
    for (again, clips) in [(false, 0), (true, 1)] {
        room.studio.action(Action::Undo(again));
        assert_eq!(doc(&room.studio).tracks[0].clips.len(), clips);
    }
    assert_eq!(doc(&room.studio), &shown);
    Ok(())
}

#[test]
fn the_selector_lists_the_playlists_ahead_of_its_commands() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.pick(0);
    act(
        &mut w.studio,
        Act::Fresh {
            copy: true,
            every: false,
        },
    );
    let ctx = egui::Context::default();
    let frame = |events| {
        let input = egui::RawInput {
            events,
            ..Default::default()
        };
        let mut what = None;
        let out = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| what = menu(ui, doc(&w.studio), 0));
        });
        let texts = out.shapes.into_iter().filter_map(|s| match s.shape {
            egui::Shape::Text(t) => Some((t.galley.text().to_owned(), t.visual_bounding_rect())),
            _ => None,
        });
        (what, texts.collect::<Vec<_>>())
    };
    frame(vec![]);
    let (_, texts) = frame(vec![]);
    let names = texts.iter().map(|t| t.0.as_str()).collect::<Vec<_>>();
    let wanted = [
        "one",
        "one.01",
        "New…",
        "Duplicate…",
        "Rename…",
        "Delete Unused…",
    ];
    assert_eq!(names, wanted);
    let lane = doc(&w.studio).playlists(0)[0].lane;
    let asks = [
        Do::Playlist(Act::Show(lane)),
        Do::Playlist(Act::Show(0)),
        Do::Playlist(NEW),
        Do::Playlist(COPY),
        Do::Rename,
        Do::Playlist(Act::Unused),
    ];
    for ((_, place), ask) in texts.iter().zip(asks) {
        let button = |pressed| Event::PointerButton {
            pos: place.center(),
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        frame(vec![Event::PointerMoved(place.center())]);
        frame(vec![button(true)]);
        assert_eq!(frame(vec![button(false)]).0, Some(ask));
    }
    Ok(())
}
