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
