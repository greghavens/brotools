use super::super::tools::tests::Window;
use super::*;
use brotools_engine::{Clips, Group};
use egui::{Event, Pos2};

fn doc(w: &Window) -> &Session {
    w.studio.doc.as_ref().unwrap()
}
fn names(w: &Window) -> Vec<&str> {
    doc(w).tracks.iter().map(|t| t.name.as_str()).collect()
}
fn set<const N: usize>(all: [usize; N]) -> BTreeSet<usize> {
    all.into()
}
fn act(w: &mut Window, what: Do) {
    w.studio.track_do(what);
    let status = &w.studio.status;
    assert!(!status.starts_with("Error"), "{status}");
    w.frame(vec![]);
}
fn undo(w: &mut Window) {
    w.studio.action(Action::Undo(false));
    w.frame(vec![]);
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
/// The two lists in one narrow column.
fn lists(w: &mut Window, events: Vec<Event>) {
    w.time += 0.4;
    let input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(160., 400.))),
        time: Some(w.time),
        events,
        ..Default::default()
    };
    let ctx = w.ctx.clone();
    let studio = &mut w.studio;
    let _ = ctx.run(input, |ctx| {
        let frame = egui::Frame::NONE;
        egui::TopBottomPanel::bottom("groups")
            .exact_height(100.)
            .frame(frame)
            .show(ctx, |ui| studio.group_list(ui));
        egui::CentralPanel::default()
            .frame(frame)
            .show(ctx, |ui| studio.track_list(ui));
    });
}
fn button(pos: Pos2, pressed: bool) -> Event {
    Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Default::default(),
    }
}
fn slide(w: &mut Window, from: Pos2, to: Pos2) {
    let moves = [
        vec![],
        vec![Event::PointerMoved(from)],
        vec![button(from, true)],
        vec![Event::PointerMoved(from.lerp(to, 0.5))],
        vec![Event::PointerMoved(to)],
        vec![button(to, false)],
        vec![],
    ];
    for events in moves {
        lists(w, events);
    }
}
fn click(w: &mut Window, at: Pos2) {
    let moves = [
        vec![],
        vec![Event::PointerMoved(at)],
        vec![button(at, true)],
        vec![button(at, false)],
        vec![],
    ];
    moves.into_iter().for_each(|events| lists(w, events));
}
/// The middle of a line of the Track List.
fn line(n: usize) -> Pos2 {
    pos2(90., 20. + 16. * n as f32 + 8.)
}

#[test]
fn names_are_chosen_one_by_one_as_a_range_and_all_at_once() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.choose(set([1]));
    act(&mut w, Do::Duplicate);
    w.frame(key(Key::Enter, Modifiers::NONE));
    assert_eq!(names(&w), ["one", "two", "two.dup1"]);
    let s = &mut w.studio;
    s.click_name(0, Modifiers::NONE);
    s.click_name(2, Modifiers::COMMAND);
    assert_eq!(s.chosen(), set([0, 2]));
    s.click_name(0, Modifiers::COMMAND);
    assert_eq!(s.chosen(), set([2]));
    s.click_name(0, Modifiers::SHIFT);
    assert_eq!(s.chosen(), set([0, 1, 2]));
    s.click_name(1, Modifiers::ALT);
    assert_eq!(s.chosen(), set([]));
    s.click_name(1, Modifiers::ALT);
    assert_eq!(s.chosen(), set([0, 1, 2]));
    s.click_name(1, Modifiers::NONE);
    assert_eq!(s.chosen(), set([1]));
    undo(&mut w);
    assert_eq!(names(&w), ["one", "two"]);
    Ok(())
}
#[test]
fn clicks_and_drags_in_the_track_list() -> Result<()> {
    let mut w = Window::new()?;
    click(&mut w, line(1));
    assert_eq!(w.studio.chosen(), set([1]));
    // Ahead of the first line.
    slide(&mut w, line(1), line(0) - vec2(0., 6.));
    assert_eq!(names(&w), ["two", "one"]);
    assert!(w.studio.board.drag.is_none());
    undo(&mut w);
    assert_eq!(names(&w), ["one", "two"]);
    // The mark at the side hides without choosing.
    let mark = pos2(7., line(0).y);
    click(&mut w, mark);
    assert!(doc(&w).tracks[0].props.hidden);
    Ok(())
}
#[test]
fn escape_leaves_a_dragged_track_in_its_place() -> Result<()> {
    let mut w = Window::new()?;
    let (from, to) = (line(1), line(0) - vec2(0., 6.));
    let escape = || key(Key::Escape, Modifiers::NONE);
    // Also when the button comes up in the same frame.
    for ends in [
        vec![escape(), vec![button(to, false)]],
        vec![[escape(), vec![button(to, false)]].concat()],
    ] {
        lists(&mut w, vec![]);
        lists(&mut w, vec![Event::PointerMoved(from)]);
        lists(&mut w, vec![button(from, true)]);
        lists(&mut w, vec![Event::PointerMoved(from.lerp(to, 0.5))]);
        lists(&mut w, vec![Event::PointerMoved(to)]);
        assert!(w.studio.board.drag.is_some());
        ends.into_iter().for_each(|events| lists(&mut w, events));
        lists(&mut w, vec![]);
        assert_eq!(names(&w), ["one", "two"]);
        assert!(w.studio.board.drag.is_none());
    }
    Ok(())
}
#[test]
fn tracks_go_into_folders_and_come_out() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.choose(set([0]));
    w.frame(key(
        Key::N,
        Modifiers::COMMAND | Modifiers::ALT | Modifiers::SHIFT,
    ));
    assert!(matches!(w.studio.board.dialog, Some(Dialog::Folder { .. })));
    w.frame(key(Key::Enter, Modifiers::NONE));
    assert_eq!(names(&w), ["Folder 1", "one", "two"]);
    assert_eq!(doc(&w).depth(1), 1);
    // Dropped on the middle of the folder.
    slide(&mut w, line(2), line(0));
    assert_eq!(doc(&w).members(0), set([1, 2]));
    w.studio.choose(set([1]));
    w.frame(key(Key::F, Modifiers::SHIFT));
    assert!(doc(&w).is_folded(1) && !seen(doc(&w), 1) && seen(doc(&w), 0));
    act(&mut w, Do::Fold);
    w.studio.choose(set([1]));
    act(&mut w, Do::Into(None));
    assert_eq!(names(&w), ["Folder 1", "two", "one"]);
    assert_eq!(doc(&w).depth(2), 0);
    // Deleting the folder can leave its track.
    w.studio.choose(set([0]));
    act(&mut w, Do::Delete);
    assert!(matches!(
        w.studio.board.dialog,
        Some(Dialog::Delete { folders: true })
    ));
    w.frame(key(Key::Enter, Modifiers::NONE));
    assert_eq!(names(&w), ["two", "one"]);
    undo(&mut w);
    assert_eq!(names(&w), ["Folder 1", "two", "one"]);
    Ok(())
}
#[test]
fn landings_name_the_place_and_the_folder() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.choose(set([0]));
    let made = |d: &mut Session, _: &std::path::Path, _: &mut MediaPool| {
        Ok(set([d.move_to_new_folder(&set([0]), "F", false, false)?]))
    };
    w.studio.rework("", made)?;
    let mut doc = doc(&w).clone();
    let at = |doc: &Session, row, part| {
        let l = landing(doc, row, part);
        (l.to, l.into, l.whole)
    };
    assert_eq!(at(&doc, 0, 0.1), (0, None, false));
    assert_eq!(at(&doc, 0, 0.5), (2, Some(0), true));
    // Behind an open folder's own row is its first place.
    assert_eq!(at(&doc, 0, 0.9), (1, Some(0), false));
    assert_eq!(at(&doc, 1, 0.9), (2, Some(0), false));
    assert_eq!(at(&doc, 2, 0.1), (2, None, false));
    doc.open_folders(&set([0]), false)?;
    assert_eq!(at(&doc, 0, 0.9), (2, None, false));
    Ok(())
}
#[test]
fn hidden_tracks_leave_the_windows_and_the_selection() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.choose(set([1]));
    act(&mut w, Do::Hide(true));
    let mut span = tools::Span::new(0, 100);
    span.extend(1, 900);
    w.studio.selection = None;
    w.studio.span = Some(span);
    assert_eq!(w.studio.area()?.tracks, set([0]));
    w.studio.run(Action::ClearRange)?;
    assert_eq!((w.clips(0).len(), w.clips(1).len()), (2, 1));
    act(&mut w, Do::ShowAll);
    assert!(doc(&w).is_shown(1));
    act(&mut w, Do::Restore);
    assert!(!doc(&w).is_shown(1));
    act(&mut w, Do::HideAll);
    act(&mut w, Do::Kind(Kind::Audio, false));
    assert!(doc(&w).is_shown(0) && doc(&w).is_shown(1));
    Ok(())
}
#[test]
fn an_edit_group_edits_all_its_tracks() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.choose(set([0, 1]));
    w.frame(key(Key::G, Modifiers::COMMAND));
    assert!(matches!(w.studio.board.dialog, Some(Dialog::Group(_))));
    w.frame(key(Key::Enter, Modifiers::NONE));
    assert_eq!(doc(&w).group_members(1), set([0, 1]));
    // One clip stands for those in its time on the other tracks.
    let whole = |w: &Window| (w.clips(0), w.clips(1));
    let before = whole(&w);
    w.studio.pick_clip(0, 0);
    assert_eq!(w.studio.area()?.clips, Clips::from([(0, 0), (1, 0)]));
    w.studio.run(Action::Move(0, 0, 500))?;
    assert_eq!((w.clips(0)[0].0, w.clips(1)[0].0), (500, 500));
    undo(&mut w);
    assert_eq!(whole(&w), before);
    w.studio.paste_target = Some(0);
    w.studio.span = Some({
        let mut s = tools::Span::new(0, 1_000);
        s.extend(0, 2_000);
        s
    });
    w.studio.run(Action::Copy(true))?;
    assert_eq!((w.clips(0).len(), w.clips(1).len()), (2, 2));
    w.studio.cursor = 1_000;
    w.studio.run(Action::Paste)?;
    assert_eq!((w.clips(0).len(), w.clips(1).len()), (3, 3));
    // Off, each track is on its own again.
    act(&mut w, Do::Group(groups::Act::Toggle(1)));
    w.studio.pick_clip(0, 0);
    assert_eq!(w.studio.area()?.clips, Clips::from([(0, 0)]));
    act(&mut w, Do::Group(groups::Act::Delete(1)));
    assert!(doc(&w).group(1).is_none());
    Ok(())
}
#[test]
fn commands_leave_tracks_between_grouped_ones_alone() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.choose(set([0]));
    let what = Duplicate::default();
    w.studio
        .rework("", |d, _, _| d.duplicate_tracks(&set([0]), &what))?;
    assert_eq!(names(&w), ["one", "one.dup1", "two"]);
    let group = Group::new(1, "Outer");
    w.studio
        .arrange("", |d| d.put_group(group, &set([0, 2]), None, true))?;
    w.studio.selection = None;
    let mut span = tools::Span::new(0, 1_000);
    span.extend(0, 2_000);
    w.studio.span = Some(span);
    for command in [edits::Command::Shift(300), edits::Command::Silence] {
        w.studio.run(Action::Command(command))?;
        assert_eq!(w.clips(1), [(0, 0, 48_000)]);
        assert_eq!(w.studio.span.as_ref().unwrap().tracks(), 0..=0);
        assert_eq!(w.clips(0), w.clips(2));
    }
    Ok(())
}
#[test]
fn grouped_controls_move_together_and_vcas_show_on_faders() -> Result<()> {
    let mut w = Window::new()?;
    let group = Group::new(1, "Both");
    w.studio
        .arrange("", |d| d.put_group(group, &set([0, 1]), None, true))?;
    let turn = |w: &mut Window, i: usize, change: &dyn Fn(&mut Track)| {
        let mut next = groups::shown(doc(w), i).into_owned();
        change(&mut next);
        w.studio.answer(i, tracks::Ask::Mix(Box::new(next)));
        w.frame(vec![]);
    };
    let gains = |w: &Window| [0, 1].map(|i| doc(w).tracks[i].gain);
    turn(&mut w, 0, &|t| t.gain = 0.5);
    assert_eq!(gains(&w), [0.5, 0.5]);
    turn(&mut w, 1, &|t| t.mute = true);
    assert!(doc(&w).tracks.iter().all(|t| t.mute));
    undo(&mut w);
    undo(&mut w);
    assert_eq!(gains(&w), [1., 1.]);
    let assign = |d: &mut Session, _: &std::path::Path, _: &mut MediaPool| {
        let at = d.add_vca("VCA 1", 9)?;
        d.assign_vca(at, Some(1), true)?;
        Ok(set([at]))
    };
    w.studio.rework("", assign)?;
    turn(&mut w, 2, &|t| t.gain = 0.5);
    assert_eq!((gains(&w), doc(&w).fader(0)), ([1., 1.], 0.5));
    turn(&mut w, 0, &|t| t.gain = 0.25);
    assert_eq!((gains(&w), doc(&w).fader(0)), ([0.5, 1.], 0.25));
    // Taking the master away asks what happens to its level.
    act(&mut w, Do::Group(groups::Act::Assign(2, None)));
    assert!(matches!(w.studio.board.dialog, Some(Dialog::Either(_))));
    w.frame(key(Key::Enter, Modifiers::NONE));
    assert_eq!(gains(&w), [0.25, 0.5]);
    Ok(())
}
fn up(key: Key) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed: false,
        repeat: false,
        modifiers: Modifiers::SHIFT,
    }
}
/// Presses a key with Shift and lets go of it.
fn tap(w: &mut Window, pressed: Key) {
    w.frame(key(pressed, Modifiers::SHIFT));
    w.frame(vec![up(pressed)]);
}
#[test]
fn sends_of_chosen_tracks_are_muted_and_come_back() -> Result<()> {
    let mut w = Window::new()?;
    let send = || brotools_engine::Send {
        bus: "Verb".into(),
        ..Default::default()
    };
    w.studio.arrange("", |d| {
        d.tracks.push(Track::auxiliary("Verb".into()));
        d.tracks[0].routing.sends = (0..7).map(|_| send()).collect();
        d.tracks[1].routing.sends = vec![send()];
        Ok(())
    })?;
    let mutes = |w: &Window| {
        [0, 1].map(|i| {
            let sends = doc(w).tracks[i].routing.sends.iter();
            sends.map(|s| u8::from(s.mute)).collect::<Vec<_>>()
        })
    };
    let (none, all) = ([vec![0; 7], vec![0]], [vec![1; 7], vec![1]]);
    w.studio.choose(set([0, 1]));
    // Some of them are open, so all are muted first.
    act(&mut w, Do::MuteSends(Bank::Second));
    assert_eq!(mutes(&w), [vec![0, 0, 0, 0, 0, 1, 1], vec![0]]);
    tap(&mut w, Key::Q);
    assert_eq!(mutes(&w), all);
    // Held down it is still one press, and no other key gets it.
    let steps = w.studio.history.done();
    for _ in 0..3 {
        w.frame(key(Key::Num4, Modifiers::SHIFT));
        assert_eq!(mutes(&w), [vec![0, 0, 0, 0, 0, 1, 1], vec![0]]);
        assert_eq!(w.studio.history.done(), steps + 1);
    }
    w.frame(vec![up(Key::Num4)]);
    assert_eq!(mutes(&w), [vec![0, 0, 0, 0, 0, 1, 1], vec![0]]);
    tap(&mut w, Key::Num5);
    assert_eq!(mutes(&w), none);
    // Each of them is one step.
    undo(&mut w);
    undo(&mut w);
    assert_eq!(mutes(&w), all);
    // Tracks that are not chosen keep theirs.
    w.studio.choose(set([1]));
    tap(&mut w, Key::Q);
    assert_eq!(mutes(&w), [vec![1; 7], vec![0]]);
    w.studio.track_do(Do::MuteSends(Bank::Second));
    assert!(w.studio.status.starts_with("Error"), "{}", w.studio.status);
    Ok(())
}
/// What a send answers to a click on it with these keys held, and to another at
/// `next` in the menu that opens.
fn click_send(mute: bool, held: Modifiers, next: Option<Pos2>) -> Option<tracks::Ask> {
    let mut track = Track::auxiliary("Verb".into());
    let send = brotools_engine::Send {
        bus: "Hall".into(),
        gain: 0.5,
        mute,
        ..Default::default()
    };
    track.routing.sends = vec![send.clone(), send.clone(), send];
    let (ctx, mut ask) = (egui::Context::default(), None);
    let place = Rect::from_min_size(Pos2::ZERO, vec2(80., 17.));
    let mut frame = |events| {
        let input = egui::RawInput {
            events,
            modifiers: held,
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| {
            egui::Area::new("send".into())
                .fixed_pos(Pos2::ZERO)
                .show(ctx, |ui| {
                    let new = tracks::send(ui, place, &track, 1, &Default::default());
                    // Resting on a control is no answer.
                    ask = new
                        .filter(|a| !matches!(a, tracks::Ask::Touch(_)))
                        .or(ask.take());
                });
        });
    };
    frame(vec![]);
    for at in [Some(place.center()), next].into_iter().flatten() {
        frame(vec![Event::PointerMoved(at)]);
        for pressed in [true, false] {
            frame(vec![Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: held,
            }]);
        }
        frame(vec![]);
    }
    ask
}
#[test]
fn a_send_is_muted_in_its_menu_or_with_all_below_it() {
    for mute in [false, true] {
        assert!(click_send(mute, Modifiers::NONE, None).is_none());
        // The button is somewhere at the top of the menu.
        let places = (18..70)
            .step_by(6)
            .flat_map(|y| (4..60).step_by(8).map(move |x| (x, y)));
        let asks = places.filter_map(|(x, y)| {
            click_send(mute, Modifiers::NONE, Some(Pos2::new(x as f32, y as f32)))
        });
        let mutes = asks.filter_map(|ask| match ask {
            tracks::Ask::MuteSends { slots, every, on } => Some((slots, every, on)),
            _ => None,
        });
        let mutes = mutes.collect::<Vec<_>>();
        assert!(!mutes.is_empty());
        assert!(
            mutes.iter().all(|m| *m == (1..2, false, !mute)),
            "{mutes:?}"
        );
        for alt in [false, true] {
            let held = Modifiers {
                ctrl: true,
                alt,
                ..Default::default()
            };
            let Some(tracks::Ask::MuteSends { slots, every, on }) = click_send(mute, held, None)
            else {
                panic!("the click does nothing")
            };
            assert_eq!((slots, every, on), (1..usize::MAX, alt, !mute));
        }
    }
}
#[test]
fn a_send_and_all_below_it_are_muted_here_or_everywhere() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.arrange("", |d| {
        d.tracks.push(Track::auxiliary("Verb".into()));
        for track in &mut d.tracks[..2] {
            track.routing.sends = (0..3)
                .map(|_| brotools_engine::Send {
                    bus: "Verb".into(),
                    ..Default::default()
                })
                .collect();
        }
        Ok(())
    })?;
    let mutes = |w: &Window| {
        [0, 1].map(|i| {
            let sends = doc(w).tracks[i].routing.sends.iter();
            sends.map(|s| s.mute).collect::<Vec<_>>()
        })
    };
    let ask = |every| tracks::Ask::MuteSends {
        slots: 1..usize::MAX,
        every,
        on: true,
    };
    w.studio.answer(0, ask(false));
    let below = vec![false, true, true];
    assert_eq!(mutes(&w), [below.clone(), vec![false; 3]]);
    w.studio.answer(0, ask(true));
    assert_eq!(mutes(&w), [below.clone(), below]);
    Ok(())
}
#[test]
fn soloed_folders_and_masters_are_heard_with_their_tracks() -> Result<()> {
    let mut w = Window::new()?;
    let folder = |d: &mut Session, _: &std::path::Path, _: &mut MediaPool| {
        Ok(set([d.move_to_new_folder(&set([1]), "F", false, false)?]))
    };
    w.studio.choose(set([1]));
    w.studio.rework("", folder)?;
    w.studio.answer(1, tracks::Ask::Solo(solo::Press::Toggle));
    let quiet = |w: &Window| {
        let rows = doc(w).tracks.iter().enumerate();
        rows.map(|(i, t)| w.studio.solo.hides(i, t))
            .collect::<Vec<_>>()
    };
    assert_eq!(quiet(&w), [true, false, false]);
    // Moved out it is no longer part of the solo.
    w.studio.choose(set([2]));
    act(&mut w, Do::Into(None));
    assert_eq!(quiet(&w), [true, false, true]);
    Ok(())
}
#[test]
fn new_folders_and_masters_take_their_place() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.choose(set([0]));
    let folder = |d: &mut Session, _: &std::path::Path, _: &mut MediaPool| {
        Ok(set([d.move_to_new_folder(&set([0]), "F", true, true)?]))
    };
    w.studio.rework("", folder)?;
    assert_eq!(doc(&w).tracks[1].routing.output.as_deref(), Some("F"));
    // A track made next to one in a folder joins it.
    w.studio.pick(1);
    w.studio.new_tracks();
    w.frame(vec![]);
    let ctx = w.ctx.clone();
    let input = egui::RawInput {
        events: key(Key::Enter, Modifiers::NONE),
        ..Default::default()
    };
    let _ = ctx.run(input, |ctx| w.studio.dialog_window(ctx));
    assert_eq!(names(&w), ["F", "one", "Audio 1", "two"]);
    assert_eq!(doc(&w).members(0), set([1, 2]));
    doc(&w).audition(&w.studio.path, &mut MediaPool::default())?;
    Ok(())
}
#[test]
fn the_live_mixer_hears_masters_folders_and_inactive_tracks() -> Result<()> {
    let mut w = Window::new()?;
    let build = |d: &mut Session, _: &std::path::Path, _: &mut MediaPool| {
        d.put_group(Group::new(1, "G"), &set([0]), None, true)?;
        let at = d.add_vca("VCA 1", 9)?;
        d.assign_vca(at, Some(1), true)?;
        d.tracks[at].gain = 0.5;
        Ok(set([d.move_to_new_folder(&set([1]), "F", false, false)?]))
    };
    w.studio.rework("", build)?;
    assert_eq!(names(&w), ["one", "F", "two", "VCA 1"]);
    let levels = |w: &Window| {
        let all = groups::levels(doc(w), &w.studio.solo).unwrap();
        all.iter().map(|t| (t.gain, t.mute)).collect::<Vec<_>>()
    };
    assert_eq!((levels(&w)[0], levels(&w)[2]), ((0.5, false), (1., false)));
    w.studio.arrange("", |d| d.set_mute(1, true))?;
    assert!(levels(&w)[2].1 && !doc(&w).tracks[2].mute);
    w.studio.choose(set([0]));
    act(&mut w, Do::Active(false));
    assert!(levels(&w)[0].1);
    Ok(())
}
#[test]
fn selections_step_over_hidden_tracks() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.rework("", |d, _, _| {
        d.duplicate_tracks(&set([0]), &Default::default())
    })?;
    w.studio.choose(set([1]));
    act(&mut w, Do::Hide(true));
    let mut span = tools::Span::new(0, 100);
    span.extend(0, 900);
    w.studio.selection = None;
    w.studio.span = Some(span);
    use edits::Select::*;
    for (how, rows) in [
        (Down, 2..=2),
        (Up, 0..=0),
        (ExtendDown, 0..=2),
        (RemoveTop, 2..=2),
        (ExtendUp, 0..=2),
        (RemoveBottom, 0..=0),
    ] {
        w.studio.run(Action::Select(how))?;
        assert_eq!(w.studio.span.as_ref().unwrap().tracks(), rows, "{how:?}");
    }
    assert!(w.studio.run(Action::Select(Up)).is_err());
    Ok(())
}
/// "one", "one.dup1" and "two", the outer ones in an edit group.
fn outer() -> Result<Window> {
    let mut w = Window::new()?;
    let what = Duplicate::default();
    w.studio
        .rework("", |d, _, _| d.duplicate_tracks(&set([0]), &what))?;
    let group = Group::new(1, "Outer");
    w.studio
        .arrange("", |d| d.put_group(group, &set([0, 2]), None, true))?;
    w.studio.pick(0);
    w.studio.selection = None;
    Ok(w)
}
fn span(w: &mut Window, tracks: [usize; 2], range: std::ops::Range<u64>) {
    let mut span = tools::Span::new(tracks[0], range.start);
    span.extend(tracks[1], range.end);
    w.studio.selection = None;
    w.studio.span = Some(span);
}
#[test]
fn a_grouped_range_is_pasted_into_its_group_or_not_at_all() -> Result<()> {
    let mut w = outer()?;
    span(&mut w, [0, 0], 1_000..2_000);
    w.studio.run(Action::Copy(false))?;
    let paste = |w: &mut Window, track: usize| {
        w.studio.pick(track);
        w.studio.selection = None;
        w.studio.cursor = 10_000;
        w.studio.run(Action::Paste)
    };
    // The track between is empty here, and still never selected.
    w.studio.arrange("", |d| {
        d.tracks[1].clips.clear();
        Ok(())
    })?;
    paste(&mut w, 0)?;
    assert_eq!((w.clips(0).len(), w.clips(2).len()), (3, 3));
    assert_eq!(w.studio.span.as_ref().unwrap().tracks(), 0..=0);
    w.studio.run(Action::ClearRange)?;
    assert_eq!(w.clips(1), []);
    undo(&mut w);
    undo(&mut w);
    undo(&mut w);
    // The group is found wherever its tracks are.
    w.studio
        .rework("", |d, _, _| d.move_tracks(&set([2]), 1, None))?;
    assert_eq!(names(&w), ["one", "two", "one.dup1"]);
    paste(&mut w, 0)?;
    assert_eq!((w.clips(1).len(), w.clips(2).len()), (3, 1));
    undo(&mut w);
    // Hidden it takes nothing, and no other track stands in for it.
    act(&mut w, Do::Eye(1));
    let before = doc(&w).clone();
    assert!(paste(&mut w, 0).is_err());
    assert_eq!(*doc(&w), before);
    Ok(())
}
#[test]
fn a_copied_block_is_pasted_past_hidden_tracks() -> Result<()> {
    let mut w = outer()?;
    act(&mut w, Do::Group(groups::Act::Delete(1)));
    span(&mut w, [0, 1], 1_000..2_000);
    w.studio.run(Action::Copy(false))?;
    act(&mut w, Do::Eye(1));
    w.studio.pick(0);
    w.studio.cursor = 10_000;
    w.studio.run(Action::Paste)?;
    assert_eq!([0, 1, 2].map(|i| w.clips(i).len()), [3, 1, 3]);
    assert_eq!(w.studio.area()?.tracks, set([0, 2]));
    Ok(())
}
#[test]
fn clips_on_hidden_tracks_cannot_be_edited() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.pick_clip(1, 0);
    act(&mut w, Do::Eye(1));
    assert_eq!(w.studio.selection, None);
    w.studio.selection = Some((1, 0));
    let before = doc(&w).clone();
    assert!(w.studio.run(Action::Delete).is_err());
    assert_eq!(*doc(&w), before);
    // Nor through a clip group that goes on in one.
    act(&mut w, Do::ShowAll);
    span(&mut w, [0, 1], 0..48_000);
    w.studio.run(Action::Command(edits::Command::Group))?;
    act(&mut w, Do::Eye(1));
    w.studio.pick_clip(0, 0);
    let before = doc(&w).clone();
    for (n, edit) in [
        Action::Delete,
        Action::Move(0, 0, 500),
        Action::Command(edits::Command::Mute),
        Action::Command(edits::Command::Split),
    ]
    .into_iter()
    .enumerate()
    {
        w.studio.cursor = 9_000;
        assert!(w.studio.run(edit).is_err(), "{n}");
        assert_eq!(*doc(&w), before);
    }
    Ok(())
}
#[test]
fn hidden_tracks_in_a_folder_keep_their_audio() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.rework("", |d, _, _| {
        Ok(set([d.move_to_new_folder(
            &set([0, 1]),
            "F",
            false,
            false,
        )?]))
    })?;
    act(&mut w, Do::Eye(2));
    span(&mut w, [0, 0], 1_000..2_000);
    w.studio.run(Action::ClearRange)?;
    assert_eq!((w.clips(1).len(), w.clips(2).len()), (2, 1));
    // Folded ones still go with their folder.
    act(&mut w, Do::FoldThis(0));
    span(&mut w, [0, 0], 3_000..4_000);
    w.studio.run(Action::ClearRange)?;
    assert_eq!((w.clips(1).len(), w.clips(2).len()), (3, 1));
    Ok(())
}
#[test]
fn an_undo_lets_go_of_the_chosen_tracks() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.arrange("", |d| d.set_mute(0, true))?;
    w.studio.choose(set([0, 1]));
    undo(&mut w);
    assert_eq!(w.studio.chosen(), set([]));
    w.studio.paste_target = Some(0);
    assert_eq!(w.studio.chosen(), set([0]));
    // Clicks in a lane choose its track alone.
    w.studio.choose(set([0, 1]));
    let at = w.at(0.5, 0, 0.7);
    for events in [
        vec![Event::PointerMoved(at)],
        vec![button(at, true)],
        vec![button(at, false)],
        vec![],
    ] {
        w.frame(events);
    }
    assert_eq!(w.studio.chosen(), set([0]));
    // Clip commands keep the tracks that were chosen.
    w.studio.choose(set([0, 1]));
    span(&mut w, [0, 1], 0..48_000);
    w.studio.run(Action::Command(edits::Command::Mute))?;
    assert_eq!(w.studio.chosen(), set([0, 1]));
    Ok(())
}
#[test]
fn a_picked_clip_is_separated_with_its_group() -> Result<()> {
    let mut w = outer()?;
    w.studio.pick_clip(0, 0);
    w.studio.cursor = 9_000;
    w.studio.run(Action::Command(edits::Command::Split))?;
    assert_eq!([0, 1, 2].map(|i| w.clips(i).len()), [2, 1, 2]);
    Ok(())
}
#[test]
fn either_answer_counts_when_the_other_cannot_be_given() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.either("Tried", |d, keep| match keep {
        true => Err("not this one".into()),
        false => d.set_mute(0, true),
    })?;
    // Return stands for the answer that is not there.
    w.frame(key(Key::Enter, Modifiers::NONE));
    assert!(!doc(&w).tracks[0].mute);
    let Some(Dialog::Either(e)) = &w.studio.board.dialog else {
        panic!("no question was asked");
    };
    assert!(e.kept.is_err() && e.lost.as_ref().is_ok_and(|d| d.tracks[0].mute));
    w.frame(key(Key::Escape, Modifiers::NONE));
    let refused = w
        .studio
        .either("", |_, keep| Err(format!("no {keep}").into()));
    assert_eq!(refused.unwrap_err().to_string(), "no true");
    Ok(())
}
#[test]
fn an_inactive_track_opens_without_its_recording() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.choose(set([1]));
    act(&mut w, Do::Active(false));
    w.studio.run(Action::Save(false))?;
    let path = w.studio.path.clone();
    std::fs::remove_file(path.with_file_name("two.wav"))?;
    let mut studio = Studio::default();
    studio.run(Action::Open(path))?;
    w.studio = studio;
    w.frame(vec![]);
    assert!(w.studio.peaks[1][0].is_empty() && !w.studio.peaks[0][0].is_empty());
    w.studio.choose(set([1]));
    w.studio.track_do(Do::Active(true));
    assert!(w.studio.status.starts_with("Error"));
    assert!(!doc(&w).is_active(1));
    Ok(())
}
#[test]
fn solos_follow_tracks_of_one_name() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.arrange("", |d| {
        d.tracks[1].name = "one".into();
        d.tracks[1].gain = 0.5;
        Ok(())
    })?;
    w.studio.answer(0, tracks::Ask::Solo(solo::Press::Toggle));
    w.studio
        .rework("", |d, _, _| d.move_tracks(&set([0]), 2, None))?;
    assert_eq!(doc(&w).tracks[1].gain, 1.);
    assert!(w.studio.solo.has(1) && !w.studio.solo.has(0));
    undo(&mut w);
    assert!(w.studio.solo.has(0) && !w.studio.solo.has(1));
    // An edit of both leaves them where they are.
    w.studio.arrange("", |d| {
        d.tracks.iter_mut().for_each(|t| t.gain = 0.25);
        Ok(())
    })?;
    undo(&mut w);
    assert!(w.studio.solo.has(0) && !w.studio.solo.has(1));
    Ok(())
}
#[test]
fn restore_knows_tracks_and_not_names() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.arrange("", |d| {
        d.tracks[1].name = "one".into();
        Ok(())
    })?;
    act(&mut w, Do::Eye(1));
    act(&mut w, Do::ShowAll);
    w.studio
        .rework("", |d, _, _| d.move_tracks(&set([1]), 0, None))?;
    act(&mut w, Do::Restore);
    let hidden = doc(&w).tracks.iter().map(|t| t.props.hidden);
    assert_eq!(hidden.collect::<Vec<_>>(), [true, false]);
    w.studio.run(Action::Save(false))?;
    let path = w.studio.path.clone();
    w.studio.run(Action::Open(path))?;
    assert!(w.studio.board.hidden.is_none());
    Ok(())
}
#[test]
fn refused_commands_leave_the_selection() -> Result<()> {
    let mut w = Window::new()?;
    span(&mut w, [0, 0], 1_000..2_000);
    w.studio.paste_target = Some(0);
    let kept = w.studio.span.clone();
    w.studio.track_do_on(1, Do::Convert);
    assert!(w.studio.status.starts_with("Error"));
    assert_eq!(w.studio.span, kept);
    assert_eq!(w.studio.chosen(), set([0]));
    Ok(())
}
#[test]
fn a_surface_moves_a_master_from_where_it_shows() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.rework("", |d, _, _| {
        let inner = d.add_vca("Inner", 9)?;
        d.put_group(Group::new(1, "G"), &set([inner]), None, true)?;
        let outer = d.add_vca("Outer", 9)?;
        d.assign_vca(outer, Some(1), true)?;
        d.tracks[outer].gain = 0.5;
        Ok(set([inner]))
    })?;
    assert_eq!((doc(&w).tracks[2].gain, doc(&w).fader(2)), (1., 0.5));
    let id = w.studio.surfaces.ids[2];
    w.studio.strip(id, brotools_surface::StripKey::Mute);
    assert!(doc(&w).tracks[2].mute);
    assert_eq!(doc(&w).tracks[2].gain, 1.);
    Ok(())
}
#[test]
fn track_names_are_typed_one_after_the_other() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.arrange("", |d| {
        d.tracks[1].routing.output = None;
        Ok(())
    })?;
    let steps = w.studio.history.done();
    w.studio.choose(set([0]));
    act(&mut w, Do::Rename);
    w.frame(key(Key::A, Modifiers::COMMAND));
    w.frame(vec![Event::Text("Kick".into())]);
    w.frame(key(Key::ArrowDown, Modifiers::COMMAND));
    w.frame(vec![]);
    w.frame(key(Key::A, Modifiers::COMMAND));
    w.frame(vec![Event::Text("Kick".into())]);
    w.frame(key(Key::Enter, Modifiers::NONE));
    // Two of one name are refused, and can be put right.
    assert_eq!(names(&w), ["one", "two"]);
    assert!(matches!(w.studio.board.dialog, Some(Dialog::Name(_))));
    w.frame(vec![]);
    w.frame(vec![Event::Text(" 2".into())]);
    w.frame(key(Key::Enter, Modifiers::NONE));
    assert_eq!(names(&w), ["Kick", "Kick 2"]);
    assert_eq!(w.studio.history.done(), steps + 1);
    undo(&mut w);
    assert_eq!(names(&w), ["one", "two"]);
    Ok(())
}
#[test]
fn batches_and_sorting_keep_what_belongs_to_a_track() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.answer(0, tracks::Ask::Solo(solo::Press::Toggle));
    w.studio.choose(set([0, 1]));
    w.frame(key(Key::R, Modifiers::ALT | Modifiers::SHIFT));
    let Some(Dialog::Batch(how)) = &mut w.studio.board.dialog else {
        panic!("no dialog");
    };
    (how.replace.on, how.replace.clear) = (true, true);
    how.replace.with = "B".into();
    how.numbers.on = true;
    how.numbers.start = 2;
    w.frame(key(Key::Enter, Modifiers::NONE));
    assert_eq!(names(&w), ["B2", "B3"]);
    assert!(w.studio.solo.has(0));
    w.studio.arrange("", |d| {
        d.rename_tracks(&std::collections::BTreeMap::from([(0, "Z".into())]))
    })?;
    w.studio.choose(set([0]));
    act(&mut w, Do::Sort(SortBy::Name));
    assert_eq!(names(&w), ["B3", "Z"]);
    assert_eq!(w.studio.chosen(), set([1]));
    assert!(w.studio.solo.has(1) && !w.studio.solo.has(0));
    for _ in 0..3 {
        undo(&mut w);
    }
    assert_eq!(names(&w), ["one", "two"]);
    assert!(w.studio.solo.has(0) && !w.studio.solo.has(1));
    Ok(())
}
#[test]
fn letters_switch_groups_only_with_the_keyboard_on_them() -> Result<()> {
    let mut w = outer()?;
    let on = |w: &Window| doc(w).group(1).unwrap().edit_on;
    w.frame(key(Key::A, Modifiers::NONE));
    assert!(on(&w));
    // Let go, or the next press would only repeat this one.
    w.frame(vec![Event::Key {
        key: Key::A,
        physical_key: None,
        pressed: false,
        repeat: false,
        modifiers: Modifiers::NONE,
    }]);
    w.frame(key(Key::Num3, Modifiers::COMMAND | Modifiers::ALT));
    w.frame(key(Key::A, Modifiers::NONE));
    assert!(!on(&w));
    // Other letters do nothing, and no command either.
    let steps = w.studio.history.done();
    w.studio.pick_clip(0, 0);
    w.studio.cursor = 9_000;
    w.frame(key(Key::S, Modifiers::NONE));
    assert_eq!(w.studio.history.done(), steps);
    w.frame(key(Key::B, Modifiers::NONE));
    assert_eq!(w.studio.history.done(), steps);
    // Nor when they are held down.
    for held in [Key::A, Key::B] {
        w.frame(vec![Event::Key {
            key: held,
            physical_key: None,
            pressed: true,
            repeat: true,
            modifiers: Modifiers::NONE,
        }]);
        assert_eq!(w.studio.history.done(), steps);
    }
    assert!(!on(&w));
    w.frame(key(Key::Num1, Modifiers::COMMAND | Modifiers::ALT));
    // Still held from before, so it is no new press.
    w.frame(key(Key::B, Modifiers::NONE));
    assert_eq!(w.studio.history.done(), steps);
    w.frame(vec![Event::Key {
        key: Key::B,
        physical_key: None,
        pressed: false,
        repeat: false,
        modifiers: Modifiers::NONE,
    }]);
    w.frame(key(Key::B, Modifiers::NONE));
    assert_eq!(w.studio.history.done(), steps + 1);
    Ok(())
}
#[test]
fn dragged_ends_and_fades_move_the_edit_group() -> Result<()> {
    use tools::Zone;
    let mut w = outer()?;
    // Two has a second less recorded ahead of it and ends sooner.
    let steps = w.studio.history.done();
    w.studio.arrange("", |d| {
        let clip = &mut d.tracks[2].clips[0];
        (clip.offset, clip.frames) = (300, 40_000);
        Ok(())
    })?;
    let edge = |w: &mut Window, zone, to| w.studio.run(Action::Edge(0, 0, zone, to));
    edge(&mut w, Zone::TrimStart, 1_000)?;
    assert_eq!(w.clips(0), [(1_000, 1_000, 47_000)]);
    assert_eq!(w.clips(1), [(0, 0, 48_000)]);
    assert_eq!(w.clips(2), [(1_000, 1_300, 39_000)]);
    assert_eq!(w.studio.history.done(), steps + 2);
    // The end lies elsewhere, so it is on its own.
    edge(&mut w, Zone::TrimEnd, 41_000)?;
    assert_eq!((w.clips(0)[0].2, w.clips(2)[0].2), (40_000, 39_000));
    edge(&mut w, Zone::FadeIn, 1_500)?;
    let ramp = |w: &Window, i: usize| doc(w).tracks[i].clips[0].fades.map(|f| f.fade_in);
    assert_eq!((ramp(&w, 0), ramp(&w, 2)), (Some(500), Some(500)));
    assert_eq!(ramp(&w, 1), None);
    // The one with the least room holds back all of them.
    undo(&mut w);
    undo(&mut w);
    w.studio.arrange("", |d| {
        d.tracks[2].clips[0].offset = 400;
        Ok(())
    })?;
    edge(&mut w, Zone::TrimStart, 0)?;
    assert_eq!((w.clips(0)[0].0, w.clips(2)[0].0), (600, 600));
    // A locked clip in the group stops the edit as a whole.
    w.studio.arrange("", |d| {
        d.toggle_edit_lock(&Clips::from([(2, 0)]))?;
        Ok(())
    })?;
    let before = doc(&w).clone();
    assert!(edge(&mut w, Zone::TrimStart, 5_000).is_err());
    assert_eq!(*doc(&w), before);
    // Off, only the clip under the mouse changes.
    act(&mut w, Do::Group(groups::Act::Toggle(1)));
    edge(&mut w, Zone::TrimStart, 5_000)?;
    assert_eq!((w.clips(0)[0].0, w.clips(2)[0].0), (5_000, 600));
    Ok(())
}
#[test]
fn copied_tracks_get_their_own_audio_back_in_any_order() -> Result<()> {
    let mut w = Window::new()?;
    // Five tracks, every other one in the group and told apart by its gain.
    for _ in 0..3 {
        w.studio.rework("", |d, _, _| {
            d.duplicate_tracks(&set([0]), &Duplicate::default())
        })?;
    }
    let group = Group::new(1, "Outer");
    w.studio
        .arrange("", |d| d.put_group(group, &set([0, 2, 4]), None, true))?;
    w.studio.arrange("", |d| {
        for (i, t) in d.tracks.iter_mut().enumerate() {
            t.name = format!("T{i}");
            t.clips
                .iter_mut()
                .for_each(|c| c.gain = 0.1 * (i + 1) as f32);
        }
        Ok(())
    })?;
    let own = |w: &Window| {
        let all = doc(w).tracks.iter();
        all.map(|t| (t.name.clone(), t.clips.iter().map(|c| c.gain).collect()))
            .collect::<std::collections::BTreeMap<String, Vec<f32>>>()
    };
    let gains = own(&w);
    w.studio.pick(0);
    span(&mut w, [0, 0], 1_000..2_000);
    w.studio.run(Action::Copy(false))?;
    w.studio
        .rework("", |d, _, _| d.move_tracks(&set([4]), 1, None))?;
    assert_eq!(names(&w), ["T0", "T4", "T1", "T2", "T3"]);
    w.studio.pick(0);
    w.studio.selection = None;
    w.studio.cursor = 10_000;
    w.studio.run(Action::Paste)?;
    for (name, clips) in own(&w) {
        let count = if ["T0", "T2", "T4"].contains(&name.as_str()) {
            3
        } else {
            1
        };
        assert_eq!(clips, vec![gains[&name][0]; count], "{name}");
    }
    Ok(())
}
#[test]
fn a_pasted_clip_is_not_selected_with_others() -> Result<()> {
    let mut w = outer()?;
    // Copied from a track on its own, and pasted into the group.
    span(&mut w, [1, 1], 0..48_000);
    w.studio.run(Action::Copy(false))?;
    w.studio.pick(0);
    w.studio.selection = None;
    w.studio.cursor = 0;
    let before = doc(&w).tracks[2].clone();
    w.studio.run(Action::Paste)?;
    // The group has a clip in the same time, which Delete would take too.
    let _ = w.studio.run(Action::Delete);
    assert_eq!(doc(&w).tracks[2], before);
    Ok(())
}
#[test]
fn hidden_clips_are_neither_rewritten_nor_restored() -> Result<()> {
    let mut w = Window::new()?;
    span(&mut w, [0, 1], 0..48_000);
    w.studio.run(Action::Command(edits::Command::Group))?;
    act(&mut w, Do::Eye(1));
    w.studio.pick_clip(0, 0);
    let before = doc(&w).clone();
    w.studio.cursor = 9_000;
    for edit in [
        edits::Command::Consolidate,
        edits::Command::Trim(edits::Cut::StartToInsertion),
        edits::Command::Trim(edits::Cut::EndToInsertion),
    ] {
        assert!(w.studio.run(Action::Command(edit)).is_err());
        assert_eq!(*doc(&w), before);
    }
    let name = edits::Command::Rename(vec![((0, 0), "New".into())]);
    assert!(w.studio.run(Action::Command(name)).is_err());
    assert_eq!(*doc(&w), before);
    // A clip that begins at the cursor is not the one that is trimmed there.
    w.studio.arrange("", |d| {
        let mut clip = d.tracks[0].clips[0].clone();
        clip.props = Default::default();
        clip.props.layer = 9;
        (clip.start, clip.frames) = (9_000, 1_000);
        d.tracks[0].clips.push(clip);
        Ok(())
    })?;
    w.studio.pick_clip(0, 0);
    w.studio.cursor = 9_000;
    let other = doc(&w).tracks[1].clone();
    let trim = edits::Command::Trim(edits::Cut::EndToInsertion);
    assert!(w.studio.run(Action::Command(trim)).is_err());
    assert_eq!(doc(&w).tracks[1], other);
    undo(&mut w);
    span(&mut w, [0, 0], 1_000..2_000);
    let trim = edits::Command::Trim(edits::Cut::ToSelection);
    assert!(w.studio.run(Action::Command(trim)).is_err());
    assert_eq!(*doc(&w), before);
    let mut w = Window::new()?;
    w.studio.pick_clip(1, 0);
    w.studio.follow_selection();
    w.studio.pick_clip(0, 0);
    w.studio.follow_selection();
    act(&mut w, Do::Eye(1));
    let (clip, kept) = (w.studio.selection, w.studio.span.clone());
    let refused = w.studio.reselect(edits::Select::Restore);
    assert_eq!(refused.unwrap_err().to_string(), edits::HIDDEN);
    assert_eq!((w.studio.selection, w.studio.span.clone()), (clip, kept));
    Ok(())
}
#[test]
fn equal_tracks_are_told_apart() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.rework("", |d, _, _| {
        d.duplicate_tracks(&set([0]), &Duplicate::default())
    })?;
    w.studio.arrange("", |d| {
        d.tracks[1].name = d.tracks[0].name.clone();
        d.tracks[1].gain = 0.5;
        Ok(())
    })?;
    assert_eq!(doc(&w).tracks[0].clips, doc(&w).tracks[1].clips);
    w.studio.answer(1, tracks::Ask::Solo(solo::Press::Toggle));
    w.studio
        .rework("", |d, _, _| d.move_tracks(&set([1]), 0, None))?;
    assert!(w.studio.solo.has(0) && !w.studio.solo.has(1));
    undo(&mut w);
    assert!(w.studio.solo.has(1) && !w.studio.solo.has(0));
    w.studio.rework("", |d, _, _| {
        d.delete_tracks(&set([1]), false)?;
        Ok(set([]))
    })?;
    assert!(!w.studio.solo.has(0));
    Ok(())
}
#[test]
fn a_deleted_track_comes_back_as_it_was_shown() -> Result<()> {
    let mut w = Window::new()?;
    act(&mut w, Do::Eye(1));
    act(&mut w, Do::ShowAll);
    w.studio.rework("", |d, _, _| {
        d.delete_tracks(&set([1]), false)?;
        Ok(set([]))
    })?;
    undo(&mut w);
    act(&mut w, Do::Restore);
    assert!(doc(&w).is_shown(0) && !doc(&w).is_shown(1));
    Ok(())
}
#[test]
fn a_dialog_that_comes_to_nothing_leaves_the_selection() -> Result<()> {
    let mut w = Window::new()?;
    for what in [Do::NewFolder, Do::Rename, Do::New] {
        span(&mut w, [0, 0], 1_000..2_000);
        w.studio.paste_target = Some(0);
        w.studio.board.chosen.clear();
        let kept = w.studio.span.clone();
        w.studio.track_do_on(1, what);
        assert_eq!(w.studio.chosen(), set([1]), "{what:?}");
        w.frame(vec![]);
        w.frame(key(Key::Escape, Modifiers::NONE));
        assert!(w.studio.board.dialog.is_none() && w.studio.dialog.is_none());
        assert_eq!((w.studio.span.clone(), w.studio.chosen()), (kept, set([0])));
    }
    Ok(())
}
#[test]
fn solos_stay_when_two_tracks_swap_names() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.answer(0, tracks::Ask::Solo(solo::Press::Toggle));
    let names_of = [(0, "two".to_owned()), (1, "one".to_owned())];
    w.studio.rework("", |d, _, _| {
        d.rename_tracks(&names_of.into())?;
        Ok(set([0]))
    })?;
    assert_eq!(names(&w), ["two", "one"]);
    for redo in [None, Some(false), Some(true)] {
        if let Some(redo) = redo {
            w.studio.run(Action::Undo(redo))?;
        }
        assert!(w.studio.solo.has(0) && !w.studio.solo.has(1), "{redo:?}");
    }
    Ok(())
}
#[test]
fn a_clicked_clip_is_pasted_without_selecting_its_group() -> Result<()> {
    let mut w = outer()?;
    // A short clip on a track of its own, and one in its time on the group.
    w.studio.arrange("", |d| {
        for i in [1, 2] {
            d.tracks[i].clips[0].frames = 5_000 - 1_000 * i as u64;
        }
        d.tracks[0].clips.clear();
        Ok(())
    })?;
    w.studio.pick_clip(1, 0);
    w.studio.run(Action::Copy(false))?;
    w.studio.pick(0);
    w.studio.selection = None;
    w.studio.cursor = 0;
    w.studio.run(Action::Paste)?;
    assert_eq!(w.clips(0).len(), 1);
    let _ = w.studio.run(Action::Delete);
    assert_eq!(w.clips(2), [(0, 0, 3_000)]);
    // Alone it is selected as before.
    act(&mut w, Do::Group(groups::Act::Toggle(1)));
    w.studio.pick(0);
    w.studio.selection = None;
    w.studio.cursor = 20_000;
    w.studio.run(Action::Paste)?;
    let made = w.clips(0).iter().position(|c| c.0 == 20_000);
    assert_eq!(w.studio.selection, made.map(|c| (0, c)));
    Ok(())
}
#[test]
fn a_revert_knows_the_tracks_that_were_saved() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.run(Action::Save(false))?;
    w.studio.answer(0, tracks::Ask::Solo(solo::Press::Toggle));
    let swapped = [(0, "two".to_owned()), (1, "one".to_owned())];
    w.studio.rework("", |d, _, _| {
        d.rename_tracks(&swapped.into())?;
        Ok(set([0]))
    })?;
    w.studio.dialog = Some(dialogs::Dialog::Revert);
    w.frame(vec![]);
    w.frame(key(Key::Enter, Modifiers::NONE));
    assert_eq!(w.studio.status, "Reverted to the saved session");
    assert_eq!(names(&w), ["one", "two"]);
    assert!(w.studio.solo.has(0) && !w.studio.solo.has(1));
    // A file from elsewhere holds other tracks, even under the same names.
    let path = w.studio.path.clone();
    let mut other = doc(&w).clone();
    other.tracks[0].clips[0].frames = 1_000;
    std::fs::write(&path, serde_json::to_vec(&other)?)?;
    let marks = |w: &Window| {
        let all = doc(w).tracks.iter().map(|t| t.props.mark.id());
        all.collect::<BTreeSet<_>>()
    };
    let old = marks(&w);
    span(&mut w, [0, 0], 1_000..2_000);
    w.studio.run(Action::Copy(false))?;
    w.studio.arrange("", |d| d.set_mute(1, true))?;
    w.studio.dialog = Some(dialogs::Dialog::Revert);
    w.frame(vec![]);
    w.frame(key(Key::Enter, Modifiers::NONE));
    assert_eq!(w.studio.status, "Reverted to the saved session");
    assert_eq!(w.clips(0)[0].2, 1_000);
    assert!(!w.studio.solo.any());
    assert!(marks(&w).is_disjoint(&old) && !marks(&w).contains(&None));
    assert!(w.studio.clipboard.is_none());
    Ok(())
}
#[test]
fn remembered_selections_know_equal_tracks() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.arrange("", |d| {
        d.tracks[1] = d.tracks[0].clone();
        d.tracks[1].gain = 0.5;
        d.tracks[1].props.mark = Default::default();
        d.mark_tracks();
        Ok(())
    })?;
    let before = doc(&w).clone();
    assert!(edits::same_tracks(&before, &before.clone()));
    w.studio
        .rework("", |d, _, _| d.move_tracks(&set([1]), 0, None))?;
    assert_eq!(doc(&w).tracks[0].gain, 0.5);
    assert!(!edits::same_tracks(&before, doc(&w)));
    Ok(())
}
#[test]
fn a_recording_that_is_away_is_not_drawn_out() -> Result<()> {
    let mut w = outer()?;
    w.studio.arrange("", |d| {
        for i in [0, 2] {
            d.tracks[i].clips[0].frames = 20_000;
        }
        d.tracks[2].clips[0].media = "away.wav".into();
        Ok(())
    })?;
    let edge = |w: &mut Window, zone, to| w.studio.run(Action::Edge(0, 0, zone, to));
    w.studio.choose(set([2]));
    act(&mut w, Do::Active(false));
    let _ = edge(&mut w, tools::Zone::TrimEnd, 30_000);
    assert_eq!((w.clips(0)[0].2, w.clips(2)[0].2), (20_000, 20_000));
    edge(&mut w, tools::Zone::TrimEnd, 10_000)?;
    assert_eq!((w.clips(0)[0].2, w.clips(2)[0].2), (10_000, 10_000));
    Ok(())
}
#[test]
fn hiding_with_inactive_can_be_restored_too() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.choose(set([1]));
    act(&mut w, Do::HideOff);
    assert!(!doc(&w).is_shown(1) && !doc(&w).is_active(1));
    act(&mut w, Do::Restore);
    assert!(doc(&w).is_shown(1) && !doc(&w).is_active(1));
    Ok(())
}
#[test]
fn a_dragged_clip_stands_for_its_own_group() -> Result<()> {
    let w = outer()?;
    // Whatever was selected when the drag began.
    assert_eq!(edits::picked(doc(&w), (0, 0))?, [(0, 0), (2, 0)].into());
    assert_eq!(edits::picked(doc(&w), (1, 0))?, [(1, 0)].into());
    Ok(())
}
#[test]
fn a_color_goes_to_the_chosen_tracks_that_show() -> Result<()> {
    let mut w = outer()?;
    let red = Some([200, 0, 0]);
    let paint = |w: &mut Window, color| {
        let color = edits::Command::Color(edits::Paint::Tracks, color);
        w.studio.run(Action::Command(color))
    };
    let colors = |w: &Window| {
        let all = doc(w).tracks.iter().map(|t| t.props.color.is_some());
        all.collect::<Vec<_>>()
    };
    w.studio.choose(set([0, 2]));
    paint(&mut w, red)?;
    assert_eq!(colors(&w), [true, false, true]);
    undo(&mut w);
    act(&mut w, Do::Eye(1));
    span(&mut w, [0, 2], 1_000..2_000);
    paint(&mut w, red)?;
    assert_eq!(colors(&w), [true, false, true]);
    // Another take of a colored lane keeps its own when it is out of sight.
    let mut w = Window::new()?;
    w.studio.arrange("", |d| {
        d.duplicate_take(0)?;
        d.mark_tracks();
        let other = d
            .tracks
            .iter()
            .position(|t| t.take.is_some_and(|t| t.lane == 1));
        let other = &mut d.tracks[other.unwrap()].props;
        (other.color, other.hidden) = (Some([0, 0, 200]), true);
        Ok(())
    })?;
    let main = |d: &Session, lane| {
        let is = |t: &brotools_engine::Track| t.take.is_some_and(|t| t.lane == lane);
        d.tracks.iter().position(is).unwrap()
    };
    let (own, other) = (main(doc(&w), 0), main(doc(&w), 1));
    span(&mut w, [own, own], 1_000..2_000);
    paint(&mut w, red)?;
    assert_eq!(doc(&w).tracks[own].props.color, red);
    assert_eq!(doc(&w).tracks[other].props.color, Some([0, 0, 200]));
    Ok(())
}
#[test]
fn tracks_that_differ_only_in_color_are_told_apart() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.arrange("", |d| {
        d.tracks[1] = d.tracks[0].clone();
        d.tracks[1].props.color = Some([200, 0, 0]);
        d.tracks[1].props.mark = Default::default();
        d.mark_tracks();
        Ok(())
    })?;
    w.studio.answer(1, tracks::Ask::Solo(solo::Press::Toggle));
    w.studio
        .rework("", |d, _, _| d.move_tracks(&set([1]), 0, None))?;
    assert!(w.studio.solo.has(0) && !w.studio.solo.has(1));
    undo(&mut w);
    assert!(w.studio.solo.has(1) && !w.studio.solo.has(0));
    Ok(())
}
#[test]
fn a_closer_look_leaves_the_chosen_tracks() -> Result<()> {
    let mut w = Window::new()?;
    let (from, to) = (w.at(0.3, 1, 0.5), w.at(0.6, 1, 0.5));
    let click = |w: &mut Window| {
        w.frame(vec![Event::PointerMoved(from)]);
        w.frame(vec![button(from, true)]);
        w.frame(vec![button(from, false)]);
        w.frame(vec![]);
    };
    w.studio.tool = tools::Tool::Zoom;
    w.studio.choose(set([0]));
    let zoom = w.studio.zoom;
    click(&mut w);
    assert!(w.studio.zoom > zoom);
    assert_eq!(w.studio.chosen(), set([0]));
    w.drag(from, to);
    assert_eq!(w.studio.chosen(), set([0]));
    // Any other tool chooses the track.
    w.studio.tool = tools::Tool::Grab;
    click(&mut w);
    assert_eq!(w.studio.chosen(), set([1]));
    Ok(())
}
#[test]
fn a_closed_folder_shows_its_tracks_in_the_universe() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.rework("", |d, _, _| {
        Ok(set([d.move_to_new_folder(
            &set([0, 1]),
            "F",
            false,
            false,
        )?]))
    })?;
    act(&mut w, Do::FoldThis(0));
    w.studio.universe.open = true;
    let inks = [1, 2].map(|i| tracks::color(doc(&w), i));
    let bars = w.shapes(vec![]).into_iter().filter_map(|s| match s {
        // The first line starts at the top of the window.
        egui::Shape::Rect(r) if r.rect.top() == 1.5 => Some(r.fill),
        _ => None,
    });
    let bars = bars.collect::<Vec<_>>();
    assert!(inks.iter().any(|ink| bars.contains(ink)), "{bars:?}");
    Ok(())
}
