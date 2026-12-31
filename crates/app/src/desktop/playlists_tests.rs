use super::super::{hear::tests::Room, tools::tests::Window};
use super::*;
use board::Do;
use brotools_engine::{CommitSource, Group};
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
        Do::Playlist(Act::Rename),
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

/// Every text that a window of its own shows.
fn texts(studio: &mut Studio, show: impl Fn(&mut Studio, &egui::Context)) -> Vec<String> {
    let ctx = egui::Context::default();
    let mut out = Vec::new();
    for _ in 0..3 {
        out = ctx.run(Default::default(), |ctx| show(studio, ctx)).shapes;
    }
    let mut found = Vec::new();
    let mut open = out.into_iter().map(|s| s.shape).collect::<Vec<_>>();
    while let Some(shape) = open.pop() {
        match shape {
            egui::Shape::Text(t) => found.push(t.galley.text().to_owned()),
            egui::Shape::Vec(more) => open.extend(more),
            _ => {}
        }
    }
    found
}
fn track(studio: &Studio, name: &str) -> usize {
    let tracks = &doc(studio).tracks;
    let own = tracks.iter().position(|t| t.name == name);
    own.unwrap_or_else(|| panic!("no track {name}"))
}
/// Another empty playlist on this track, by its selector.
fn fresh(studio: &mut Studio, name: &str) {
    let act = Act::Fresh {
        copy: false,
        every: false,
    };
    studio.track_do_on(track(studio, name), Do::Playlist(act));
    assert!(!studio.status.starts_with("Error"), "{}", studio.status);
}

#[test]
fn the_selector_works_on_its_own_track_whatever_is_selected() -> Result<()> {
    let mut w = Window::new()?;
    for name in ["one", "two"] {
        fresh(&mut w.studio, name);
    }
    let (one, two) = (track(&w.studio, "one.01"), track(&w.studio, "two.01"));
    let both = BTreeSet::from([one, two]);
    w.studio.choose(both.clone());
    let press = |w: &mut Window, act| w.studio.track_do_on(two, Do::Playlist(act));
    press(&mut w, Act::Unused);
    let said = texts(&mut w.studio, |s, ctx| s.track_dialog(ctx));
    assert!(said.contains(&"Select the playlists of two.01 to delete:".into()));
    assert!(said.contains(&"two".into()) && !said.contains(&"one".into()));
    let Some(board::Dialog::Unused(unused)) = &mut w.studio.board.dialog else {
        panic!("no dialog");
    };
    unused.click(0, Modifiers::NONE);
    w.frame(key(Key::Enter, Modifiers::NONE));
    let count = |s: &Studio, i| doc(s).playlists(i).len();
    assert_eq!(rows(&w.studio), ["one.01", "two.01"]);
    let (one, two) = (track(&w.studio, "one.01"), track(&w.studio, "two.01"));
    assert_eq!([one, two].map(|i| count(&w.studio, i)), [2, 1]);
    assert_eq!(w.studio.chosen(), BTreeSet::from([one, two]));
    // So do the other commands of the menu.
    fresh(&mut w.studio, "two.01");
    assert_eq!(rows(&w.studio), ["one.01", "two.02"]);
    show(&mut w.studio, two, "two.01");
    assert_eq!(rows(&w.studio), ["one.01", "two.01"]);
    for (act, wanted) in [
        (NEW, "Name the playlist of two.01:"),
        (Act::Rename, "Name the track:"),
    ] {
        w.studio.track_do_on(two, Do::Playlist(act));
        let said = texts(&mut w.studio, |s, ctx| s.track_dialog(ctx));
        assert!(said.contains(&wanted.into()), "{said:?}");
        assert!(!said.contains(&"one.01".into()));
        w.studio.board.dialog = None;
    }
    assert_eq!(w.studio.chosen(), BTreeSet::from([one, two]));
    Ok(())
}

#[test]
fn nothing_is_deleted_once_the_playlists_are_others() -> Result<()> {
    let mut w = Window::new()?;
    fresh(&mut w.studio, "two");
    let ask = |w: &mut Window| {
        let two = track(&w.studio, "two.01");
        w.studio.track_do_on(two, Do::Playlist(Act::Unused));
        match w.studio.board.dialog.take() {
            Some(board::Dialog::Unused(mut unused)) => {
                unused.click(0, Modifiers::NONE);
                unused
            }
            _ => panic!("no dialog"),
        }
    };
    type Change = fn(&mut Studio) -> Result<()>;
    let changes: [Change; 3] = [
        // The other one shows by now, or there is one more, or another name.
        |s| s.playlist_act(Act::Step(true), Some(track(s, "two.01"))),
        |s| {
            fresh(s, "two.01");
            Ok(())
        },
        |s| {
            let names = [(track(s, "two.01"), "three".into())].into();
            s.rework("Renamed", |d, _, _| {
                d.rename_tracks(&names)?;
                Ok(BTreeSet::new())
            })
        },
    ];
    for change in changes {
        let unused = ask(&mut w);
        change(&mut w.studio)?;
        let (before, steps) = (doc(&w.studio).clone(), w.studio.history.done());
        assert!(w.studio.delete_unused(&unused).is_err());
        assert_eq!(doc(&w.studio), &before);
        assert_eq!(w.studio.history.done(), steps);
        w.studio.action(Action::Undo(false));
    }
    // A track that only has another place still is the one that was asked about.
    let unused = ask(&mut w);
    let two = track(&w.studio, "two.01");
    w.studio.rework("Moved", |d, _, _| {
        d.move_tracks(&BTreeSet::from([two]), 0, None)
    })?;
    w.studio.delete_unused(&unused)?;
    assert_eq!(doc(&w.studio).tracks.len(), 2);
    Ok(())
}

#[test]
fn a_selection_outlasts_a_switch_with_both_ends() -> Result<()> {
    let mut w = Window::new()?;
    // Drawn from the lower track to the upper one, and from right to left.
    let mut span = tools::Span::new(1, 9_000);
    span.extend(0, 2_000);
    w.studio.pick(0);
    w.studio.span = Some(span.clone());
    fresh(&mut w.studio, "one");
    let now = w.studio.span.clone().unwrap();
    let two = track(&w.studio, "two");
    assert_eq!((now.tracks(), now.range()), (0..=two, 2_000..9_000));
    assert_eq!(now.head(), (0, 2_000));
    assert_eq!(w.studio.chosen(), BTreeSet::from([0]));
    // A place without a length, and time that was drawn along the ruler, down to
    // the last lane there is, with no track chosen.
    w.studio.span = Some(tools::Span::new(two, 5_000));
    show(&mut w.studio, 0, "one");
    assert_eq!(w.studio.span, Some(tools::Span::new(two, 5_000)));
    fresh(&mut w.studio, "two");
    let last = doc(&w.studio).tracks.len() - 1;
    assert!(doc(&w.studio).is_aside(last));
    w.studio.choose(BTreeSet::new());
    let mut span = tools::Span::new(0, 100);
    span.extend(last, 700);
    w.studio.span = Some(span);
    show(&mut w.studio, 0, "one.01");
    let two = track(&w.studio, "two.01");
    let now = w.studio.span.clone().unwrap();
    assert_eq!((now.tracks(), now.head()), (0..=two, (two, 700)));
    assert!(w.studio.chosen().is_empty());
    // A clip of a track that does not switch stays selected itself.
    show(&mut w.studio, two, "two");
    w.studio.pick_clip(two, 0);
    show(&mut w.studio, 0, "one");
    assert_eq!(w.studio.selection, Some((two, 0)));
    assert_eq!((&w.studio.span, w.studio.chosen()), (&None, [two].into()));
    Ok(())
}

#[test]
fn moved_and_copied_tracks_are_chosen_without_their_playlists() -> Result<()> {
    let mut w = Window::new()?;
    fresh(&mut w.studio, "one");
    w.studio.pick(0);
    w.studio.track_do(Do::Duplicate);
    w.frame(key(Key::Enter, Modifiers::NONE));
    let copy = track(&w.studio, "one.01.dup1");
    assert_eq!(doc(&w.studio).playlists(copy).len(), 2);
    assert_eq!(w.studio.chosen(), BTreeSet::from([copy]));
    let end = doc(&w.studio).tracks.len();
    w.studio.rework("Moved", |d, _, _| {
        d.move_tracks(&BTreeSet::from([copy]), end, None)
    })?;
    let copy = track(&w.studio, "one.01.dup1");
    assert_eq!(w.studio.chosen(), BTreeSet::from([copy]));
    assert_eq!(w.studio.reveal, Some(copy));
    assert_eq!(w.studio.board.chosen, BTreeSet::from([copy]));
    // The next command finds only what it can work on.
    w.frame(key(Key::ArrowDown, Modifiers::SHIFT));
    assert_eq!(w.studio.status, "Changed the playlist");
    assert!(rows(&w.studio).contains(&"one.dup1"));
    // Even a stray choice does not count.
    w.studio.board.chosen = (0..end).collect();
    w.studio.paste_target = Some(0);
    let all = doc(&w.studio).rows().collect::<BTreeSet<_>>();
    assert_eq!(w.studio.chosen(), all);
    Ok(())
}

#[test]
fn playlists_aside_have_no_strip_no_block_and_no_clip_to_go_to() -> Result<()> {
    let mut w = Window::new()?;
    // Both tracks play the same recording.
    let next = w.studio.doc.as_mut().unwrap();
    next.tracks[1].clips = next.tracks[0].clips.clone();
    w.studio.rework("In a folder", |d, _, _| {
        d.move_to_new_folder(&BTreeSet::from([0]), "Band", false, false)?;
        Ok(BTreeSet::new())
    })?;
    let ink = |s: &Studio| tracks::color(doc(s), track(s, "two"));
    let before = ink(&w.studio);
    fresh(&mut w.studio, "one");
    assert_eq!(ink(&w.studio), before);
    let one = track(&w.studio, "one.01");
    assert_eq!(board::inside(doc(&w.studio), 0), [one]);
    // The clip that shows is found, not the one that lies ahead of it.
    let two = track(&w.studio, "two");
    let spots = |s: &Studio| {
        let all = doc(s).clip_list().into_values();
        all.map(|r| r.spots.first().copied()).collect::<Vec<_>>()
    };
    assert_eq!(spots(&w.studio), [Some((two, 0))]);
    fresh(&mut w.studio, "two");
    // Nothing shows it any more, and it can still be placed.
    assert_eq!(spots(&w.studio), [None]);
    w.studio.open_routes(routes::Page::Bus);
    let said = texts(&mut w.studio, |s, ctx| s.routing_window(ctx));
    let strips = said.iter().filter(|t| t.ends_with("  AUDIO")).cloned();
    let mut strips = strips.collect::<Vec<_>>();
    strips.sort();
    assert_eq!(strips, ["01  AUDIO", "02  AUDIO", "03  AUDIO"]);
    assert!(!said.contains(&"one".into()) && said.contains(&"one.01".into()));
    Ok(())
}

#[test]
fn whatever_deletes_playlists_says_so_first() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.rework("In a folder", |d, _, _| {
        d.move_to_new_folder(&BTreeSet::from([0]), "Band", false, false)?;
        Ok(BTreeSet::new())
    })?;
    let own = "Their alternate playlists are deleted with them.".to_owned();
    let members = "Delete Member Tracks also deletes their alternate playlists.".to_owned();
    let commit = "The alternate playlists of the source tracks are deleted with them.".to_owned();
    let asked = |w: &mut Window, name: &str| {
        w.studio.pick(track(&w.studio, name));
        w.studio.track_do(Do::Delete);
        let said = texts(&mut w.studio, |s, ctx| s.track_dialog(ctx));
        w.studio.board.dialog = None;
        [said.contains(&own), said.contains(&members)]
    };
    assert_eq!(asked(&mut w, "Band"), [false; 2]);
    fresh(&mut w.studio, "one");
    assert_eq!(asked(&mut w, "Band"), [false, true]);
    assert_eq!(asked(&mut w, "one.01"), [true, false]);
    assert_eq!(asked(&mut w, "two"), [false; 2]);
    for (name, source, says) in [
        ("one.01", CommitSource::Delete, true),
        ("one.01", CommitSource::Mute, false),
        ("two", CommitSource::Delete, false),
    ] {
        w.studio.pick(track(&w.studio, name));
        w.studio.track_do(Do::Render(freeze::Press::Commit));
        w.studio.freezer.source(source);
        let said = texts(&mut w.studio, |s, ctx| s.freezer_window(ctx));
        assert_eq!(said.contains(&commit), says, "{name} {source:?}");
    }
    Ok(())
}

#[test]
fn a_recording_of_a_pair_aside_keeps_both_sides() -> Result<()> {
    let mut w = Window::new()?;
    // Both tracks are pairs, and only the first plays: a side of one file each.
    let next = w.studio.doc.as_mut().unwrap();
    let mut clip = next.tracks[0].clips[0].clone();
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: next.sample_rate,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let wide = w.studio.path.with_file_name("Wide.wav");
    let mut writer = hound::WavWriter::create(&wide, spec)?;
    (0..clip.frames * 2).try_for_each(|n| writer.write_sample((n % 2) as i16))?;
    writer.finalize()?;
    (clip.media, clip.sha256, clip.offset) = ("Wide.wav".into(), None, 0);
    let blank = next.tracks[1].clone();
    next.tracks.clear();
    for (group, name) in [(1, "Room"), (2, "Hall")] {
        for (side, end) in [(1, "L"), (2, "R")] {
            let mut track = blank.clone();
            track.name = format!("{name} · {end}");
            track.props.mark = Default::default();
            clip.props.channel = Some(side - 1);
            track.clips = if group == 1 {
                vec![clip.clone()]
            } else {
                vec![]
            };
            track.take = Some(brotools_engine::Take {
                group,
                lane: 0,
                side,
            });
            next.tracks.push(track);
        }
    }
    next.mark_tracks();
    fresh(&mut w.studio, "Room · L");
    let own = doc(&w.studio);
    let rows = own.clip_list().into_values().collect::<Vec<_>>();
    assert!(rows.len() == 1 && rows[0].spots.is_empty() && rows[0].is_used());
    let held = rows[0].clip.clone().into_owned();
    assert_eq!(held.props.channel, None);
    let hall = track(&w.studio, "Hall · L");
    let mut next = own.clone();
    let path = w.studio.path.clone();
    next.lay_clip(&path, &held, hall, 0, (false, false))?;
    let sides = next.linked([hall]).into_iter();
    let sides = sides.map(|i| next.tracks[i].clips[0].props.channel);
    assert_eq!(sides.collect::<Vec<_>>(), [Some(0), Some(1)]);
    Ok(())
}

#[test]
fn an_audiosuite_key_stays_on_its_track() -> Result<()> {
    let mut w = Window::new()?;
    let gate = brotools_engine::plugins::spec("gate").unwrap();
    w.studio.open_audiosuite(gate);
    let key = |s: &Studio| s.suites.keys().next().unwrap();
    w.studio.suites.set_key("one");
    fresh(&mut w.studio, "one");
    assert_eq!(key(&w.studio).as_deref(), Some("one.01"));
    // The playlist that is aside is not offered, and not taken for a key.
    let offered = w.studio.key_names();
    assert_eq!(offered, ["one.01", "two"]);
    show(&mut w.studio, 0, "one");
    assert_eq!(key(&w.studio).as_deref(), Some("one"));
    w.studio.action(Action::Undo(false));
    assert_eq!(key(&w.studio).as_deref(), Some("one.01"));
    Ok(())
}
