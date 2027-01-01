use super::super::tools::tests::{Window, near};
use super::*;
use brotools_engine::{Clips, midi::Grid};
use egui::{Event, Key, Modifiers};

impl Window {
    fn select(&mut self, from: f32, to: f32, tracks: (usize, usize)) {
        self.drag(self.at(from, tracks.0, 0.2), self.at(to, tracks.1, 0.2));
    }
    /// Takes hold of a clip without moving it.
    fn pick(&mut self, second: f32, track: usize) {
        let at = self.at(second, track, 0.7);
        self.click(at);
    }
    pub fn click(&mut self, at: egui::Pos2) {
        let button = |pressed| Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        self.frame(vec![Event::PointerMoved(at)]);
        self.frame(vec![button(true)]);
        self.frame(vec![button(false)]);
        self.frame(vec![]);
    }
    fn press(&mut self, modifiers: Modifiers, key: Key) {
        let event = |pressed| Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        };
        self.frame(vec![event(true)]);
        self.frame(vec![event(false)]);
    }
    fn command(&mut self, command: Command) {
        self.studio.action(Action::Command(command));
        let status = &self.studio.status;
        assert!(!status.starts_with("Error"), "{status}");
        self.frame(vec![]);
    }
    fn undo(&mut self) {
        self.studio.action(Action::Undo(false));
        self.frame(vec![]);
    }
    fn doc(&self) -> &Session {
        self.studio.doc.as_ref().unwrap()
    }
    fn clip(&self, track: usize, clip: usize) -> &Clip {
        &self.doc().tracks[track].clips[clip]
    }
    fn sorted(&self, track: usize) -> Vec<(u64, u64, u64)> {
        let mut clips = self.clips(track);
        clips.sort_unstable();
        clips
    }
    fn range(&self) -> Range<u64> {
        self.studio.span.as_ref().unwrap().range()
    }
    fn steps(&self) -> usize {
        self.studio.history.done()
    }
    /// Exact times, where the drag of a mouse is not the point.
    fn span(&mut self, range: Range<u64>, tracks: (usize, usize)) {
        let mut span = tools::Span::new(tracks.0, range.start);
        span.extend(tracks.1, range.end);
        self.studio.selection = None;
        self.studio.span = Some(span);
        self.frame(vec![]);
    }
}
const WHOLE: [(u64, u64, u64); 1] = [(0, 0, 48_000)];
/// As the system reports it. On a Mac, Control is a key of its own.
const COMMAND: Modifiers = Modifiers {
    ctrl: !cfg!(target_os = "macos"),
    mac_cmd: cfg!(target_os = "macos"),
    command: true,
    ..Modifiers::NONE
};

#[test]
fn a_locked_clip_asks_before_it_changes_and_stays_locked() -> Result<()> {
    let mut window = Window::new()?;
    window.pick(0.5, 0);
    window.press(COMMAND, Key::L);
    assert!(window.clip(0, 0).props.lock.edit);
    assert_eq!(window.steps(), 1);
    // A trim with the mouse, the inspector and commands all ask.
    window.drag(window.at(0.998, 0, 0.7), window.at(0.75, 0, 0.7));
    assert_eq!(window.clips(0), WHOLE);
    assert!(window.studio.editing.dialog.is_some());
    window.press(Modifiers::NONE, Key::Escape);
    assert!(window.studio.editing.dialog.is_none());
    assert_eq!(window.clips(0), WHOLE);
    window.studio.cursor = 24_000;
    window.studio.action(Action::Split);
    assert!(window.studio.editing.dialog.is_some());
    window.press(Modifiers::NONE, Key::Enter);
    assert_eq!(window.clips(0).len(), 2);
    assert!(
        window.doc().tracks[0]
            .clips
            .iter()
            .all(|c| c.props.lock.edit)
    );
    assert_eq!(window.steps(), 2);
    // Leave holds for one edit only.
    assert!(!window.studio.allowed());
    window.pick(0.25, 0);
    window.studio.action(Action::Delete);
    assert!(window.studio.editing.dialog.is_some());
    assert_eq!(window.clips(0).len(), 2);
    Ok(())
}
#[test]
fn a_time_locked_clip_trims_but_does_not_move() -> Result<()> {
    let mut window = Window::new()?;
    window.pick(0.5, 0);
    window.command(Command::TimeLock);
    window.drag(window.at(0.3, 0, 0.7), window.at(0.5, 0, 0.7));
    assert_eq!(window.clips(0), WHOLE);
    assert!(window.studio.status.contains("time locked"));
    window.drag(window.at(0.998, 0, 0.7), window.at(0.75, 0, 0.7));
    near(window.clips(0)[0].2, 36_000);
    Ok(())
}
#[test]
fn front_and_back_change_which_clip_is_grabbed() -> Result<()> {
    let mut window = Window::new()?;
    window.span(24_000..36_000, (0, 0));
    window.studio.run(Action::SeparateRange)?;
    // The middle part comes to lie over the first.
    window.drag(window.at(0.6, 0, 0.7), window.at(0.35, 0, 0.7));
    let over = window.studio.selection;
    window.pick(0.4, 0);
    let middle = window.studio.selection.unwrap();
    near(window.clip(0, middle.1).start, 12_000);
    assert!(over.is_none() || over == Some(middle));
    window.command(Command::Front(false));
    window.pick(0.4, 0);
    assert_ne!(window.studio.selection, Some(middle));
    window.studio.selection = Some(middle);
    window.command(Command::Front(true));
    window.pick(0.4, 0);
    assert_eq!(window.studio.selection, Some(middle));
    Ok(())
}
#[test]
fn mute_covers_every_selected_clip() -> Result<()> {
    let mut window = Window::new()?;
    window.span(0..48_000, (0, 1));
    window.press(COMMAND, Key::M);
    assert!(window.clip(0, 0).muted && window.clip(1, 0).muted);
    window.press(COMMAND, Key::M);
    assert!(!window.clip(0, 0).muted && !window.clip(1, 0).muted);
    assert_eq!(window.steps(), 2);
    Ok(())
}
#[test]
fn a_group_is_one_clip_until_it_is_ungrouped() -> Result<()> {
    let mut window = Window::new()?;
    window.span(12_000..36_000, (0, 1));
    window.press(COMMAND | Modifiers::ALT, Key::G);
    assert_eq!(window.steps(), 1);
    assert_eq!(window.clips(0).len(), 3);
    // One grab moves both tracks.
    window.studio.mode = tools::Mode::Grid;
    window.studio.grid = Grid::Samples(6_000);
    window.drag(window.at(0.5, 0, 0.7), window.at(0.625, 0, 0.7));
    for track in 0..2 {
        assert!(window.clips(track).contains(&(18_000, 12_000, 24_000)));
    }
    // Copies become a group of their own.
    window.studio.action(Action::Copy(false));
    window.studio.span = None;
    window.studio.selection = None;
    window.studio.paste_target = Some(0);
    window.studio.cursor = 48_000;
    window.studio.action(Action::Paste);
    let groups = |w: &Window| {
        let clips = w.doc().tracks.iter().flat_map(|t| &t.clips);
        let ids = clips.flat_map(|c| c.props.groups.first().map(|g| g.id));
        ids.collect::<BTreeSet<_>>().len()
    };
    assert_eq!(groups(&window), 2);
    window.undo();
    window.pick(0.6, 0);
    window.press(COMMAND | Modifiers::ALT, Key::U);
    // Each track keeps the group it has inside the common one.
    assert_eq!(groups(&window), 2);
    window.press(COMMAND | Modifiers::ALT, Key::R);
    assert_eq!(groups(&window), 1);
    window.command(Command::Ungroup { all: true });
    assert_eq!(groups(&window), 0);
    Ok(())
}
#[test]
fn the_gap_in_a_group_selects_the_group() -> Result<()> {
    let mut window = Window::new()?;
    window.span(12_000..36_000, (0, 0));
    window.studio.run(Action::ClearRange)?;
    window.span(0..48_000, (0, 0));
    window.command(Command::Group);
    window.pick(0.5, 0);
    assert!(window.studio.selection.is_some());
    window.studio.action(Action::Delete);
    assert!(window.clips(0).is_empty());
    Ok(())
}
#[test]
fn the_loop_dialog_loops_and_unloop_removes_or_flattens() -> Result<()> {
    let mut window = Window::new()?;
    window.span(12_000..48_000, (0, 0));
    window.studio.run(Action::ClearRange)?;
    window.pick(0.1, 0);
    window.press(COMMAND | Modifiers::ALT, Key::L);
    assert!(window.studio.editing.dialog.is_some());
    window.press(Modifiers::NONE, Key::Enter);
    let two = [(0, 0, 12_000), (12_000, 0, 12_000)];
    assert_eq!(window.sorted(0), two);
    window.studio.ask_unloop();
    window.press(Modifiers::NONE, Key::Enter);
    assert_eq!(window.clips(0), [(0, 0, 12_000)]);
    window.undo();
    window.pick(0.1, 0);
    window.command(Command::Unloop(Unloop::Flatten));
    assert_eq!(window.sorted(0), two);
    let clips = &window.doc().tracks[0].clips;
    assert!(clips.iter().all(|c| c.props.groups.is_empty()), "{clips:?}");
    window.span(0..12_000, (0, 0));
    window.command(Command::Loop(LoopTo::Length(12_000 + 6_000), None));
    assert!(window.sorted(0).iter().any(|c| c.2 == 6_000));
    Ok(())
}
#[test]
fn a_new_name_shows_in_place_of_the_recording() -> Result<()> {
    let mut window = Window::new()?;
    window.pick(0.5, 1);
    window.press(COMMAND | Modifiers::SHIFT, Key::R);
    window.frame(vec![]);
    window.press(COMMAND, Key::A);
    window.frame(vec![Event::Text("Verse".into())]);
    window.press(Modifiers::NONE, Key::Enter);
    assert!(window.studio.editing.dialog.is_none());
    let name = clip_list::title(window.clip(1, 0));
    assert!(name.contains("Verse"), "{name}");
    window.undo();
    assert_eq!(clip_list::title(window.clip(1, 0)), "two");
    Ok(())
}
#[test]
fn clip_gain_is_cleared() -> Result<()> {
    let mut window = Window::new()?;
    let doc = window.studio.doc.as_mut().unwrap();
    doc.set_clip_gain(&Clips::from([(0, 0)]), 0.5)?;
    window.pick(0.5, 0);
    window.command(Command::ClearGain);
    assert_eq!(window.clip(0, 0).gain, 1.);
    Ok(())
}
#[test]
fn the_sync_point_meets_the_grid() -> Result<()> {
    let mut window = Window::new()?;
    window.span(24_000..48_000, (0, 0));
    window.studio.run(Action::ClearRange)?;
    window.pick(0.25, 0);
    window.studio.cursor = 5_000;
    window.command(Command::Sync);
    assert_eq!(window.clip(0, 0).sync_point(), Some(5_000));
    window.studio.mode = tools::Mode::Grid;
    window.studio.grid = Grid::Samples(12_000);
    window.drag(window.at(0.3, 0, 0.7), window.at(0.45, 0, 0.7));
    assert_eq!(window.clip(0, 0).sync_point(), Some(12_000));
    window.studio.mode = tools::Mode::Slip;
    window.drag(window.at(0.3, 0, 0.7), window.at(0.35, 0, 0.7));
    window.press(COMMAND, Key::Num0);
    assert_eq!(window.clip(0, 0).sync_point(), Some(12_000));
    window.command(Command::Unsync);
    assert_eq!(window.clip(0, 0).sync_point(), None);
    Ok(())
}
#[test]
fn repeat_shift_and_silence_move_what_the_dialogs_say() -> Result<()> {
    let mut window = Window::new()?;
    window.span(12_000..48_000, (0, 0));
    window.studio.run(Action::ClearRange)?;
    window.pick(0.1, 0);
    window.press(Modifiers::ALT, Key::R);
    window.press(Modifiers::NONE, Key::Enter);
    let two = [(0, 0, 12_000), (12_000, 0, 12_000)];
    assert_eq!(window.sorted(0), two);
    assert_eq!(window.range(), 12_000..24_000);
    window.command(Command::Shift(6_000));
    assert_eq!(window.sorted(0)[1].0, 18_000);
    assert_eq!(window.range(), 18_000..30_000);
    // The dialog takes what was typed, here in bars and beats.
    window.studio.ask_shift();
    window.frame(vec![]);
    window.press(COMMAND, Key::A);
    window.frame(vec![Event::Text("0|1|000".into())]);
    window.press(Modifiers::NONE, Key::Enter);
    assert_eq!(window.sorted(0)[1].0, 42_000);
    // Shuffle makes room, Slip clears.
    window.span(4_000..6_000, (0, 0));
    window.command(Command::Silence);
    assert_eq!(window.sorted(0)[1], (6_000, 6_000, 6_000));
    window.undo();
    window.studio.mode = tools::Mode::Shuffle;
    window.span(4_000..6_000, (0, 0));
    window.command(Command::Silence);
    assert_eq!(window.sorted(0)[1], (6_000, 4_000, 8_000));
    Ok(())
}
#[test]
fn spacing_clips_measures_each_group_edge() -> Result<()> {
    let w = Window::new()?;
    let mut doc = w.doc().clone();
    let mut first = doc.tracks[0].clips[0].clone();
    first.frames = 1000;
    let mut second = first.clone();
    second.start = 4000;
    doc.tracks[0].clips = vec![first.clone(), second.clone()];
    first.frames = 2000;
    doc.tracks[1].clips = vec![first, second];
    doc.group_clips(&[0, 1].into(), 0..2000, None)?;
    doc.space_clips(&[(0, 0), (0, 1), (1, 1)].into(), 50)?;
    assert_eq!(doc.tracks[0].clips[1].start, 1050);
    assert_eq!(doc.tracks[1].clips[1].start, 2050);
    Ok(())
}
#[test]
fn spacing_clips_keeps_the_first_and_is_one_edit() -> Result<()> {
    let mut w = Window::new()?;
    w.span(12000..24000, (0, 0));
    w.studio.run(Action::ClearRange)?;
    let old = w.doc().clone();
    w.span(0..48000, (0, 0));
    w.command(Command::Space(250));
    assert_eq!(w.sorted(0), [(0, 0, 12000), (12250, 24000, 24000)]);
    assert_eq!(w.range(), 0..36250);
    w.undo();
    assert_eq!(w.doc(), &old);
    w.span(0..48000, (0, 0));
    assert!(w.studio.command(Command::Space(u64::MAX)).is_err());
    assert_eq!(w.doc(), &old);
    w.command(Command::Space(0));
    assert_eq!(w.sorted(0)[1].0, 12000);
    Ok(())
}
#[test]
fn snapping_closes_the_gap_on_either_side() -> Result<()> {
    let mut window = Window::new()?;
    window.span(12_000..24_000, (0, 0));
    window.studio.run(Action::ClearRange)?;
    window.pick(0.8, 0);
    window.command(Command::Snap(Snap::Previous));
    assert_eq!(window.sorted(0)[1].0, 12_000);
    window.undo();
    window.pick(0.1, 0);
    window.command(Command::Snap(Snap::Next));
    assert_eq!(window.sorted(0)[0].0, 12_000);
    Ok(())
}
#[test]
fn trims_follow_the_cursor_the_selection_and_the_file() -> Result<()> {
    let mut window = Window::new()?;
    let held = Modifiers::ALT | Modifiers::SHIFT;
    window.click(window.at(0.25, 0, 0.2));
    let at = window.studio.cursor;
    near(at, 12_000);
    window.press(held, Key::Num7);
    assert_eq!(window.clips(0), [(at, at, 48_000 - at)]);
    window.click(window.at(0.75, 0, 0.2));
    let end = window.studio.cursor;
    window.press(held, Key::Num8);
    assert_eq!(window.clips(0), [(at, at, end - at)]);
    window.span(20_000..30_000, (0, 0));
    window.command(Command::Trim(Cut::ToSelection));
    assert_eq!(window.clips(0), [(20_000, 20_000, 10_000)]);
    window.span(15_000..32_000, (0, 0));
    window.command(Command::Trim(Cut::Fill(true, false)));
    assert_eq!(window.clips(0), [(15_000, 15_000, 15_000)]);
    window.command(Command::Trim(Cut::Fill(false, true)));
    assert_eq!(window.clips(0), [(15_000, 15_000, 17_000)]);
    window.pick(0.5, 0);
    window.command(Command::Trim(Cut::File(true, false)));
    assert_eq!(window.clips(0), [(0, 0, 32_000)]);
    window.command(Command::Trim(Cut::File(true, true)));
    assert_eq!(window.clips(0), WHOLE);
    Ok(())
}
#[test]
fn filling_stops_at_the_neighbour() -> Result<()> {
    let mut window = Window::new()?;
    window.span(12_000..24_000, (0, 0));
    window.studio.run(Action::ClearRange)?;
    window.span(6_000..30_000, (0, 0));
    window.command(Command::Trim(Cut::Fill(true, true)));
    // The first clip fills the gap and the second then has no room left.
    assert_eq!(window.sorted(0), [(0, 0, 24_000), (24_000, 24_000, 24_000)]);
    Ok(())
}
#[test]
fn separating_on_the_grid_heals_again() -> Result<()> {
    let mut window = Window::new()?;
    window.studio.grid = Grid::Samples(12_000);
    window.span(0..48_000, (0, 1));
    window.studio.ask_grid();
    window.press(Modifiers::NONE, Key::Enter);
    for track in 0..2 {
        let starts = window.sorted(track).iter().map(|c| c.0).collect::<Vec<_>>();
        assert_eq!(starts, [0, 12_000, 24_000, 36_000]);
    }
    assert_eq!(window.steps(), 1);
    window.press(COMMAND, Key::H);
    assert_eq!(
        (window.clips(0), window.clips(1)),
        (WHOLE.into(), WHOLE.into())
    );
    // A pad moves every cut ahead of its line.
    window.command(Command::SeparateOnGrid(10));
    assert_eq!(window.sorted(0)[1].0, 11_520);
    Ok(())
}
#[test]
fn consolidating_writes_one_new_file() -> Result<()> {
    let mut window = Window::new()?;
    window.span(12_000..24_000, (0, 0));
    window.studio.run(Action::ClearRange)?;
    let old = window.clip(0, 0).media.clone();
    window.span(0..48_000, (0, 0));
    window.press(Modifiers::ALT | Modifiers::SHIFT, Key::Num3);
    assert_eq!(window.clips(0), WHOLE, "{}", window.studio.status);
    assert_ne!(window.clip(0, 0).media, old);
    window.undo();
    assert_eq!(window.clips(0).len(), 2);
    Ok(())
}
#[test]
fn strip_silence_shows_and_takes_away_the_gap() -> Result<()> {
    let mut window = Window::new()?;
    window.span(12_000..36_000, (0, 0));
    window.studio.run(Action::ClearRange)?;
    window.span(0..48_000, (0, 0));
    window.command(Command::Consolidate);
    window.press(COMMAND, Key::U);
    window.frame(vec![]);
    let since = std::time::Instant::now();
    let command = loop {
        let strip = window.studio.editing.strip.as_ref().unwrap();
        let command = strip.command(Strip::Strip);
        if matches!(&command, Command::Strip(found, ..) if !found.is_empty()) {
            break command;
        }
        assert!(since.elapsed().as_secs() < 20, "{}", window.studio.status);
        std::thread::sleep(std::time::Duration::from_millis(5));
        window.frame(vec![]);
    };
    window.command(command);
    assert_eq!(window.sorted(0), [(0, 0, 12_000), (36_000, 36_000, 12_000)]);
    assert_eq!(window.range(), 0..48_000);
    Ok(())
}
#[test]
fn selections_change_size_and_place_and_come_back() -> Result<()> {
    let mut window = Window::new()?;
    window.select(0.25, 0.5, (0, 0));
    let first = window.range();
    let length = first.end - first.start;
    let mut go = |how| {
        window.studio.reselect(how).unwrap();
        window.frame(vec![]);
        let span = window.studio.span.as_ref().unwrap();
        (span.range(), span.tracks())
    };
    assert_eq!(go(Select::Double).0, first.start..first.end + length);
    assert_eq!(go(Select::Halve).0, first);
    assert_eq!(go(Select::Right).0, first.end..first.end + length);
    assert_eq!(go(Select::Left).0, first);
    assert_eq!(go(Select::Down).1, 1..=1);
    assert_eq!(go(Select::Up).1, 0..=0);
    assert_eq!(go(Select::ExtendDown).1, 0..=1);
    assert_eq!(go(Select::RemoveTop).1, 1..=1);
    assert_eq!(go(Select::ExtendUp).1, 0..=1);
    assert_eq!(go(Select::RemoveBottom), (first.clone(), 0..=0));
    assert!(window.studio.reselect(Select::Up).is_err());
    window.click(window.at(0.9, 1, 0.2));
    window.press(COMMAND | Modifiers::ALT, Key::Z);
    assert_eq!(window.range(), first);
    // None of it is an edit.
    assert_eq!(window.steps(), 0);
    window.studio.rework("", |doc, _, _| {
        let mut hidden = doc.tracks[0].clone();
        hidden.name = "Hidden".into();
        hidden.props.hidden = true;
        doc.tracks.insert(1, hidden);
        doc.tracks
            .insert(1, brotools_engine::Track::auxiliary("Aux".into()));
        let mut last = doc.tracks[3].clone();
        last.name = "Last".into();
        doc.tracks.push(last);
        Ok(Default::default())
    })?;
    window.studio.mark(tools::Span::over(0..=0, &first))?;
    let keys = Modifiers {
        mac_cmd: true,
        ..Modifiers::COMMAND | Modifiers::ALT | start::START
    };
    window.press(keys, Key::Semicolon);
    assert_eq!(window.studio.span.as_ref().unwrap().tracks(), 3..=3);
    window.press(keys, Key::P);
    assert_eq!(window.studio.span.as_ref().unwrap().tracks(), 0..=0);
    window.press(keys | Modifiers::SHIFT, Key::Semicolon);
    assert_eq!(window.studio.span.as_ref().unwrap().tracks(), 0..=3);
    window.studio.mark(tools::Span::over(3..=3, &first))?;
    window.press(keys | Modifiers::SHIFT, Key::P);
    assert_eq!(window.studio.span.as_ref().unwrap().tracks(), 0..=3);
    assert_eq!(window.range(), first);
    window.press(keys, Key::Semicolon);
    assert_eq!(window.studio.span.as_ref().unwrap().tracks(), 1..=4);
    assert_eq!(window.range(), first);
    assert!(
        window
            .studio
            .reselect(Select::SameKind {
                down: true,
                extend: false
            })
            .is_err()
    );
    Ok(())
}
#[test]
fn duplicate_and_extend_selects_both() -> Result<()> {
    let mut window = Window::new()?;
    window.span(0..12_000, (0, 0));
    window.studio.action(Action::Extend);
    assert_eq!(window.range(), 0..24_000, "{}", window.studio.status);
    assert_eq!(window.steps(), 1);
    assert!(window.clips(0).contains(&(12_000, 0, 12_000)));
    Ok(())
}
#[test]
fn a_selection_goes_to_the_main_playlist() -> Result<()> {
    let mut window = Window::new()?;
    window.studio.action(Action::DuplicateTake(0));
    let doc = window.doc();
    let lane = |n| {
        let mut rows = doc.tracks.iter();
        rows.position(|t| t.take.is_some_and(|t| t.lane == n))
    };
    let (main, other) = (lane(0).unwrap(), lane(1).unwrap());
    window.studio.span = Some(tools::Span::new(main, 0));
    window.studio.span.as_mut().unwrap().extend(main, 48_000);
    window.studio.run(Action::ClearRange)?;
    window.span(12_000..24_000, (other, other));
    let held = egui::Modifiers::ALT | egui::Modifiers::SHIFT;
    window.press(held, egui::Key::ArrowUp);
    assert_eq!(window.clips(main), [(12_000, 12_000, 12_000)]);
    Ok(())
}
#[test]
fn a_failed_command_changes_nothing_and_says_why() -> Result<()> {
    let mut window = Window::new()?;
    for command in [
        Command::Group,
        Command::EditLock,
        Command::Consolidate,
        Command::Snap(Snap::Next),
    ] {
        window.studio.action(Action::Command(command));
        assert!(window.studio.status.starts_with("Error · select"));
    }
    window.pick(0.5, 0);
    for command in [Command::Snap(Snap::Next), Command::Regroup] {
        window.studio.action(Action::Command(command));
        assert!(window.studio.status.starts_with("Error · "));
    }
    assert_eq!((window.steps(), window.clips(0)), (0, WHOLE.into()));
    Ok(())
}
#[test]
fn both_menus_open_in_every_state() -> Result<()> {
    let mut window = Window::new()?;
    window.pick(0.5, 0);
    for doc in [window.studio.doc.clone(), None] {
        window.studio.doc = doc;
        let studio = &mut window.studio;
        let _ = egui::Context::default().run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                studio.edit_menu(ui);
                studio.clip_menu(ui);
            });
        });
    }
    Ok(())
}
#[test]
fn a_shortcut_released_within_the_frame_still_counts() -> Result<()> {
    let mut window = Window::new()?;
    window.pick(0.5, 0);
    let event = |pressed, modifiers| Event::Key {
        key: Key::L,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers,
    };
    // Nothing is held any more when the frame begins.
    window.quick(vec![event(true, COMMAND), event(false, COMMAND)]);
    assert!(window.clip(0, 0).props.lock.edit);
    assert!(window.studio.locations.is_none());
    Ok(())
}
/// Three clips on the first track, the outer two in a group and the one
/// between them left alone.
fn surrounded() -> Result<Window> {
    let mut window = Window::new()?;
    window.span(12_000..24_000, (0, 0));
    window.studio.run(Action::ClearRange)?;
    window.span(30_000..48_000, (0, 0));
    window.studio.run(Action::ClearRange)?;
    window.span(0..30_000, (0, 0));
    window.command(Command::Group);
    let clips = &mut window.studio.doc.as_mut().unwrap().tracks[0].clips;
    let mut alone = clips[0].clone();
    *alone.props = Default::default();
    (alone.start, alone.offset, alone.frames) = (14_000, 40_000, 4_000);
    clips.push(alone);
    let doc = window.studio.doc.clone().unwrap();
    let (path, pool) = (window.studio.path.clone(), window.studio.pool.clone());
    window.studio.refresh(doc, path, pool)?;
    window.studio.selection = Some((0, 0));
    window.frame(vec![]);
    Ok(window)
}
#[test]
fn cutting_a_group_leaves_the_clip_between_its_members() -> Result<()> {
    let mut window = surrounded()?;
    window.studio.action(Action::Copy(true));
    assert_eq!(window.clips(0), [(14_000, 40_000, 4_000)]);
    window.studio.paste_target = Some(1);
    window.studio.cursor = 48_000;
    window.studio.action(Action::Paste);
    let pasted = [(0, 0, 48_000), (48_000, 0, 12_000), (72_000, 24_000, 6_000)];
    assert_eq!(window.sorted(1), pasted, "{}", window.studio.status);
    Ok(())
}
#[test]
fn duplicating_a_group_copies_its_members_alone() -> Result<()> {
    let mut window = surrounded()?;
    window.studio.action(Action::Duplicate);
    assert_eq!(window.range(), 30_000..60_000);
    let offsets = window.sorted(0).iter().map(|c| c.1).collect::<Vec<_>>();
    assert_eq!(offsets, [0, 40_000, 24_000, 0, 24_000]);
    let mut window = surrounded()?;
    window.studio.mode = tools::Mode::Shuffle;
    let before = window.clips(0);
    window.studio.action(Action::Duplicate);
    assert!(window.studio.status.starts_with("Error"));
    assert_eq!(window.clips(0), before);
    Ok(())
}
#[test]
fn the_selection_stays_on_its_clip_when_others_go() -> Result<()> {
    let mut window = surrounded()?;
    // The second member goes on, and a clip behind it takes its old place.
    window.studio.selection = Some((0, 1));
    window.studio.paste_target = Some(0);
    window.studio.cursor = 26_000;
    window.command(Command::Trim(Cut::StartToInsertion));
    let (track, clip) = window.studio.selection.unwrap();
    assert_eq!(window.clips(track)[clip], (26_000, 26_000, 4_000));
    // A clip that is gone leaves nothing selected.
    let mut window = surrounded()?;
    window.studio.cursor = 26_000;
    window.command(Command::Trim(Cut::StartToInsertion));
    assert_eq!(window.studio.selection, None);
    Ok(())
}
#[test]
fn muting_a_locked_clip_asks_first() -> Result<()> {
    let mut window = Window::new()?;
    window.pick(0.5, 0);
    window.command(Command::EditLock);
    window.span(0..48_000, (0, 1));
    window.press(COMMAND, Key::M);
    assert!(window.studio.editing.dialog.is_some());
    assert!(!window.clip(0, 0).muted && !window.clip(1, 0).muted);
    assert_eq!(window.steps(), 1);
    window.press(Modifiers::NONE, Key::Enter);
    assert!(window.clip(0, 0).muted && window.clip(1, 0).muted);
    Ok(())
}
#[test]
fn an_allowed_edit_happens_where_it_was_asked_for() -> Result<()> {
    let mut window = Window::new()?;
    window.pick(0.5, 0);
    window.command(Command::EditLock);
    window.studio.cursor = 24_000;
    window.studio.action(Action::Split);
    // Playback moves the cursor on while the question is open.
    window.studio.cursor = 30_000;
    window.press(Modifiers::NONE, Key::Enter);
    assert_eq!(window.sorted(0)[1].0, 24_000);
    // Another session under the question voids it.
    window.studio.selection = Some((0, 0));
    window.studio.cursor = 12_000;
    window.studio.action(Action::Split);
    assert!(window.studio.editing.dialog.is_some());
    window.studio.doc.as_mut().unwrap().tracks[1].name = "other".into();
    window.press(Modifiers::NONE, Key::Enter);
    assert_eq!(window.clips(0).len(), 2);
    assert!(window.studio.status.contains("has changed"));
    Ok(())
}
#[test]
fn a_restored_selection_is_where_a_clip_is_pasted() -> Result<()> {
    let mut window = Window::new()?;
    window.pick(0.5, 1);
    window.studio.action(Action::Copy(false));
    window.span(6_000..12_000, (0, 0));
    window.span(24_000..36_000, (1, 1));
    window.studio.action(Action::Select(Select::Restore));
    assert_eq!(window.range(), 6_000..12_000);
    assert_eq!(window.studio.cursor, 6_000);
    assert_eq!(window.studio.paste_target, Some(0));
    window.studio.action(Action::Select(Select::Right));
    assert_eq!(window.studio.cursor, 12_000);
    window.studio.action(Action::Paste);
    assert!(window.clips(0).contains(&(12_000, 0, 48_000)));
    assert_eq!(window.clips(1), WHOLE);
    Ok(())
}
#[test]
fn a_copy_does_not_regroup_with_the_originals() -> Result<()> {
    let mut window = Window::new()?;
    window.span(24_000..48_000, (0, 0));
    window.studio.run(Action::SeparateRange)?;
    window.span(0..48_000, (0, 0));
    window.command(Command::Group);
    window.command(Command::Ungroup { all: true });
    window.pick(0.75, 0);
    window.studio.action(Action::Duplicate);
    let copy = window.studio.selection.unwrap();
    assert_eq!(window.clip(copy.0, copy.1).start, 48_000);
    window.studio.action(Action::Command(Command::Regroup));
    assert!(window.studio.status.starts_with("Error"));
    let clips = &window.doc().tracks[0].clips;
    assert!(clips.iter().all(|c| c.props.groups.is_empty()));
    Ok(())
}
#[test]
fn the_inspector_mutes_a_group_as_a_whole() -> Result<()> {
    let mut window = surrounded()?;
    let muted = Clip {
        muted: true,
        ..window.clip(0, 0).clone()
    };
    window.studio.action(Action::Edit(muted));
    let clips = &window.doc().tracks[0].clips;
    let state = clips.iter().map(|c| c.muted).collect::<Vec<_>>();
    assert_eq!(state, [true, true, false], "{}", window.studio.status);
    Ok(())
}
#[test]
fn quantized_clips_stay_selected() -> Result<()> {
    let mut window = Window::new()?;
    window.span(8_000..9_000, (0, 0));
    window.command(Command::Trim(Cut::ToSelection));
    window.studio.grid = Grid::Samples(12_000);
    window.span(8_000..9_000, (0, 0));
    window.command(Command::Quantize);
    assert_eq!(window.clips(0), [(12_000, 8_000, 1_000)]);
    assert_eq!(window.range(), 12_000..13_000);
    Ok(())
}
#[test]
fn an_unreadable_shift_is_not_applied() -> Result<()> {
    let mut window = Window::new()?;
    window.pick(0.5, 0);
    window.studio.ask_shift();
    window.frame(vec![]);
    window.press(COMMAND, Key::A);
    window.frame(vec![Event::Text("0|1|000x".into())]);
    // Leaving the field keeps what was typed.
    window.press(Modifiers::NONE, Key::Tab);
    window.frame(vec![]);
    window.press(Modifiers::NONE, Key::Enter);
    assert_eq!(window.clips(0), WHOLE);
    assert!(window.studio.editing.dialog.is_some());
    assert!(window.studio.status.contains("type the amount"));
    Ok(())
}
#[test]
fn another_session_brings_no_earlier_selection_back() -> Result<()> {
    let mut window = Window::new()?;
    window.span(0..12_000, (0, 0));
    window.span(12_000..24_000, (1, 1));
    let path = window.studio.path.clone();
    window.studio.run(Action::Open(path))?;
    window.frame(vec![]);
    assert!(window.studio.reselect(Select::Restore).is_err());
    Ok(())
}
#[test]
fn a_cut_ahead_of_the_last_grid_line_counts() -> Result<()> {
    let mut window = Window::new()?;
    window.studio.grid = Grid::Samples(12_000);
    window.span(0..48_000, (0, 0));
    window.command(Command::SeparateOnGrid(10));
    let starts = window.sorted(0).iter().map(|c| c.0).collect::<Vec<_>>();
    assert_eq!(starts, [0, 11_520, 23_520, 35_520, 47_520]);
    Ok(())
}
#[test]
fn a_twin_does_not_take_the_place_of_a_lost_clip() -> Result<()> {
    let mut window = surrounded()?;
    // The same audio at the same place, but outside the group.
    let mut doc = window.doc().clone();
    let mut twin = doc.tracks[0].clips[0].clone();
    *twin.props = Default::default();
    doc.tracks[0].clips.push(twin);
    let twin = doc.tracks[0].clips.len() - 1;
    let (path, pool) = (window.studio.path.clone(), window.studio.pool.clone());
    window.studio.refresh(doc.clone(), path, pool)?;
    let mut next = doc.clone();
    next.tracks[0].clips.remove(0);
    assert_eq!(follow(&doc, &next, (0, 0), false), None);
    assert_eq!(follow(&doc, &next, (0, twin), false), Some((0, twin - 1)));
    // Nor when the twin was cut as well.
    let last = &mut next.tracks[0].clips[twin - 1];
    (last.start, last.offset, last.frames) = (2_000, 2_000, 10_000);
    assert_eq!(follow(&doc, &next, (0, 0), false), None);
    Ok(())
}
#[test]
fn quantized_clips_do_not_select_what_lies_between() -> Result<()> {
    let mut window = Window::new()?;
    for gap in [0..8_000, 9_000..21_000, 22_000..22_500, 23_500..48_000] {
        window.span(gap, (0, 0));
        window.studio.run(Action::ClearRange)?;
    }
    window.studio.grid = Grid::Samples(12_000);
    window.span(8_000..22_000, (0, 0));
    window.command(Command::Quantize);
    let starts = window.sorted(0).iter().map(|c| c.0).collect::<Vec<_>>();
    assert_eq!(starts, [12_000, 22_500, 24_000]);
    assert!(!window.studio.ranged());
    window.studio.action(window.studio.deletion());
    assert_eq!(window.clips(0).len(), 3);
    Ok(())
}
#[test]
fn copies_on_separate_tracks_do_not_select_those_between() -> Result<()> {
    let mut window = Window::new()?;
    // A third track, and a group on the outer two.
    let mut doc = window.doc().clone();
    let mut third = doc.tracks[0].clone();
    third.name = "three".into();
    doc.tracks.push(third);
    doc.tracks[1].clips[0].start = 48_000;
    doc.group_clips(&BTreeSet::from([0, 2]), 0..48_000, None)?;
    let (path, pool) = (window.studio.path.clone(), window.studio.pool.clone());
    window.studio.refresh(doc, path, pool)?;
    for how in [Action::Duplicate, Action::Extend] {
        window.studio.selection = Some((0, 0));
        window.studio.action(how);
        assert!(!window.studio.ranged(), "{}", window.studio.status);
        assert_eq!(window.studio.area()?.range, 48_000..96_000);
        window.studio.action(window.studio.deletion());
        assert_eq!(window.clips(0), WHOLE);
        assert_eq!(window.clips(1), [(48_000, 0, 48_000)]);
        assert_eq!(window.clips(2), WHOLE);
    }
    Ok(())
}
#[test]
fn a_fine_grid_works_with_a_long_pad() -> Result<()> {
    let mut window = Window::new()?;
    window.studio.grid = Grid::Samples(1);
    window.span(0..100, (0, 0));
    window.command(Command::SeparateOnGrid(99));
    // One cut at each of the frames 1 to 99.
    assert_eq!(window.clips(0).len(), 100);
    Ok(())
}
#[test]
fn strip_silence_needs_a_selection_and_spares_clips_between() -> Result<()> {
    let mut window = surrounded()?;
    window.studio.open_strip();
    let found = |window: &mut Window| {
        for _ in 0..400 {
            window.frame(vec![]);
            let strip = window.studio.editing.strip.as_ref().unwrap();
            if let Command::Strip(found, ..) = strip.command(Strip::Strip)
                && !found.is_empty()
            {
                return found.iter().map(|s| s.clip()).collect::<Vec<_>>();
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        vec![]
    };
    assert_eq!(found(&mut window), [0, 1]);
    window.span(0..30_000, (0, 0));
    assert_eq!(found(&mut window), [0, 1, 2]);
    window.studio.span = None;
    window.frame(vec![]);
    let strip = window.studio.editing.strip.as_ref().unwrap();
    assert!(matches!(strip.command(Strip::Strip), Command::Strip(f, ..) if f.is_empty()));
    assert!(strip.idle());
    Ok(())
}
/// A third track, and a group on the outer two. The middle one has `other`.
fn sparse(frames: u64, other: (u64, u64)) -> Result<Window> {
    let mut window = Window::new()?;
    let mut doc = window.doc().clone();
    let mut third = doc.tracks[0].clone();
    third.name = "three".into();
    doc.tracks.push(third);
    (doc.tracks[1].clips[0].start, doc.tracks[1].clips[0].frames) = other;
    doc.group_clips(&BTreeSet::from([0, 2]), 0..frames, None)?;
    let (path, pool) = (window.studio.path.clone(), window.studio.pool.clone());
    window.studio.refresh(doc, path, pool)?;
    window.studio.selection = Some((0, 0));
    window.frame(vec![]);
    Ok(window)
}
#[test]
fn splitting_one_of_two_equal_clips_does_not_select_the_other() -> Result<()> {
    let mut window = Window::new()?;
    let doc = window.studio.doc.as_mut().unwrap();
    let twin = doc.tracks[0].clips[0].clone();
    doc.tracks[0].clips.push(twin);
    let doc = doc.clone();
    let (path, pool) = (window.studio.path.clone(), window.studio.pool.clone());
    window.studio.refresh(doc, path, pool)?;
    window.studio.selection = Some((0, 1));
    window.studio.cursor = 24_000;
    window.command(Command::Split);
    assert_eq!(window.clips(0).len(), 3);
    assert_eq!(window.studio.selection, None);
    Ok(())
}
#[test]
fn a_repeated_group_is_selected_by_its_own_copy() -> Result<()> {
    // The copy ends inside a clip whose rest stays behind it.
    let mut window = sparse(12_000, (12_000, 12_000))?;
    window.studio.action(Action::Duplicate);
    assert!(!window.studio.ranged());
    assert_eq!(window.studio.area()?.range, 12_000..24_000);
    window.studio.action(Action::Delete);
    let rest = [(0, 0, 12_000), (24_000, 24_000, 24_000)];
    assert_eq!(
        (window.sorted(0), window.sorted(2)),
        (rest.into(), rest.into())
    );
    assert_eq!(window.clips(1), [(12_000, 0, 12_000)]);
    Ok(())
}
#[test]
fn a_range_that_an_edit_made_does_not_grow_over_others() -> Result<()> {
    let mut window = sparse(12_000, (24_000, 12_000))?;
    window.studio.action(Action::Duplicate);
    assert_eq!(window.range(), 12_000..24_000);
    window.command(Command::Loop(LoopTo::Count(2), None));
    assert!(!window.studio.ranged());
    assert_eq!(window.studio.area()?.range, 12_000..36_000);
    window.studio.action(window.studio.deletion());
    assert_eq!(window.clips(1), [(24_000, 0, 12_000)]);
    Ok(())
}
#[test]
fn a_pasted_group_does_not_select_the_tracks_between() -> Result<()> {
    let mut window = sparse(12_000, (24_000, 12_000))?;
    window.studio.action(Action::Copy(false));
    window.studio.selection = None;
    window.studio.paste_target = Some(0);
    window.studio.cursor = 24_000;
    window.studio.action(Action::Paste);
    assert!(!window.studio.ranged());
    assert_eq!(window.studio.area()?.range, 24_000..36_000);
    window.studio.action(window.studio.deletion());
    assert_eq!(window.clips(1), [(24_000, 0, 12_000)]);
    Ok(())
}
#[test]
fn a_picked_group_comes_back_as_a_group() -> Result<()> {
    let mut window = sparse(12_000, (0, 12_000))?;
    window.span(36_000..48_000, (1, 1));
    window.studio.action(Action::Select(Select::Restore));
    assert_eq!(window.studio.selection, Some((0, 0)));
    window.studio.action(window.studio.deletion());
    assert_eq!(window.clips(1), [(0, 0, 12_000)]);
    Ok(())
}
#[test]
fn a_restored_range_is_still_one_that_an_edit_made() -> Result<()> {
    let mut window = sparse(12_000, (36_000, 12_000))?;
    for _ in 0..2 {
        window.studio.action(Action::Duplicate);
        window.frame(vec![]);
    }
    assert_eq!(window.range(), 24_000..36_000);
    window.studio.action(Action::Select(Select::Restore));
    assert_eq!(window.range(), 12_000..24_000);
    window.command(Command::Loop(LoopTo::Count(3), None));
    assert!(!window.studio.ranged());
    window.studio.action(window.studio.deletion());
    assert_eq!(window.clips(1), [(36_000, 0, 12_000)]);
    Ok(())
}
#[test]
fn a_group_that_is_gone_is_not_restored_as_a_range() -> Result<()> {
    let mut window = sparse(12_000, (0, 12_000))?;
    window.studio.action(Action::Delete);
    window.frame(vec![]);
    window.studio.action(Action::Select(Select::Restore));
    assert!(window.studio.status.contains("have changed"));
    assert!(!window.studio.ranged() && window.studio.selection.is_none());
    window.studio.action(window.studio.deletion());
    assert_eq!(window.clips(1), [(0, 0, 12_000)]);
    Ok(())
}
#[test]
fn a_range_moved_away_from_a_group_is_not_a_drawn_one() -> Result<()> {
    let mut window = sparse(12_000, (36_000, 12_000))?;
    window.studio.action(Action::Select(Select::Right));
    assert_eq!(window.range(), 12_000..24_000);
    assert!(!window.studio.drawn());
    window.span(12_000..36_000, (0, 0));
    window.studio.action(Action::Select(Select::Halve));
    assert!(window.studio.drawn());
    Ok(())
}
#[test]
fn a_cleared_clip_is_not_restored_as_its_equal() -> Result<()> {
    let mut window = Window::new()?;
    let doc = window.studio.doc.as_mut().unwrap();
    let twin = doc.tracks[0].clips[0].clone();
    doc.tracks[0].clips.push(twin);
    let doc = doc.clone();
    let (path, pool) = (window.studio.path.clone(), window.studio.pool.clone());
    window.studio.refresh(doc, path, pool)?;
    let restore = |window: &mut Window| {
        window.studio.action(Action::Select(Select::Restore));
        window.studio.selection
    };
    // Nothing changed, so the same one comes back.
    window.studio.selection = Some((0, 1));
    window.frame(vec![]);
    window.span(0..12_000, (1, 1));
    assert_eq!(restore(&mut window), Some((0, 1)));
    window.frame(vec![]);
    window.studio.action(Action::Delete);
    window.frame(vec![]);
    assert_eq!(restore(&mut window), None);
    window.studio.action(window.studio.deletion());
    assert_eq!(window.clips(0), WHOLE);
    Ok(())
}
#[test]
fn drawing_the_range_of_an_edit_again_makes_it_a_drawn_one() -> Result<()> {
    let mut window = Window::new()?;
    window.select(0.25, 0.5, (0, 0));
    let range = window.studio.span.clone();
    window.studio.editing.made = range.clone();
    assert!(!window.studio.drawn());
    window.select(0.25, 0.5, (0, 0));
    assert_eq!(window.studio.span, range);
    assert!(window.studio.drawn());
    Ok(())
}
#[test]
fn a_remembered_clip_survives_only_edits_that_leave_its_place() -> Result<()> {
    let start = || -> Result<Window> {
        let mut window = Window::new()?;
        window.pick(0.5, 0);
        window.command(Command::Trim(Cut::EndToInsertion));
        window.studio.action(Action::Duplicate);
        window.studio.selection = Some((0, 0));
        window.frame(vec![]);
        Ok(window)
    };
    let restore = |window: &mut Window| {
        window.frame(vec![]);
        window.studio.action(Action::Select(Select::Restore));
        window.studio.selection
    };
    // The copy slides to where the cleared original was, equal to it.
    let mut window = start()?;
    let length = window.clip(0, 0).frames;
    window.studio.mode = tools::Mode::Shuffle;
    window.studio.action(Action::Delete);
    assert_eq!(window.clips(0), [(0, 0, length)]);
    assert_eq!(restore(&mut window), None);
    assert!(window.studio.status.contains("have changed"));
    window.studio.action(window.studio.deletion());
    assert_eq!(window.clips(0).len(), 1);
    // New cuts on the track move the places of its clips.
    let mut window = start()?;
    window.span(length + 100..length + 200, (0, 0));
    window.studio.action(Action::SeparateRange);
    assert_eq!(restore(&mut window), None);
    // Muting another clip, or cutting on another track, moves none.
    let mut window = start()?;
    window.studio.selection = Some((0, 1));
    window.command(Command::Mute);
    assert_eq!(restore(&mut window), Some((0, 0)));
    let mut window = start()?;
    window.span(100..200, (1, 1));
    window.studio.action(Action::SeparateRange);
    assert_eq!(restore(&mut window), Some((0, 0)));
    Ok(())
}
#[test]
fn a_restored_clip_puts_the_cursor_where_it_is_now() -> Result<()> {
    let mut window = Window::new()?;
    window.pick(0.5, 0);
    window.command(Command::Move(0, 0, 6_000));
    window.span(0..12_000, (1, 1));
    window.studio.action(Action::Select(Select::Restore));
    assert_eq!(window.studio.selection, Some((0, 0)));
    assert_eq!(window.studio.cursor, 6_000);
    Ok(())
}
fn load(window: &mut Window, clips: Vec<Clip>) -> Result<()> {
    let mut doc = window.doc().clone();
    doc.tracks[0].clips = clips;
    let (path, pool) = (window.studio.path.clone(), window.studio.pool.clone());
    window.studio.refresh(doc, path, pool)
}
fn restored(window: &mut Window) -> Option<(usize, usize)> {
    window.studio.span = None;
    window.studio.selection = None;
    window.frame(vec![]);
    window.studio.action(Action::Select(Select::Restore));
    window.studio.selection
}
#[test]
fn a_piece_of_another_clip_is_not_taken_for_a_cleared_one() -> Result<()> {
    let mut window = Window::new()?;
    let part = |clip: &Clip, start, offset, frames| Clip {
        start,
        offset,
        frames,
        ..clip.clone()
    };
    let clip = window.clip(0, 0).clone();
    let clips = vec![part(&clip, 0, 0, 300), part(&clip, 100, 200, 100)];
    load(&mut window, clips)?;
    window.studio.selection = Some((0, 1));
    window.frame(vec![]);
    window.studio.mode = tools::Mode::Shuffle;
    let mut span = tools::Span::new(0, 100);
    span.extend(0, 200);
    (window.studio.selection, window.studio.span) = (None, Some(span));
    window.studio.run(Action::ClearRange)?;
    assert_eq!(window.sorted(0), [(0, 0, 100), (100, 200, 100)]);
    assert_eq!(restored(&mut window), None);
    Ok(())
}
#[test]
fn undo_gives_up_remembered_clips() -> Result<()> {
    // Undoing a paste brings its clip back to the front of the list.
    let mut window = Window::new()?;
    window.pick(0.5, 0);
    window.command(Command::Trim(Cut::EndToInsertion));
    let one = window.clip(0, 0).clone();
    let twin = Clip {
        start: 30_000,
        frames: one.frames.min(10_000),
        ..one.clone()
    };
    let early = Clip {
        start: 0,
        ..twin.clone()
    };
    load(&mut window, vec![early, twin.clone(), twin])?;
    window.span(0..10_000, (0, 0));
    window.studio.action(Action::Copy(false));
    window.studio.action(Action::Paste);
    assert_eq!(window.clip(0, 2).start, 0);
    window.studio.span = None;
    window.studio.selection = Some((0, 1));
    window.frame(vec![]);
    window.undo();
    assert_eq!(restored(&mut window), None);
    // A jump over several edits can end where it began.
    let mut window = Window::new()?;
    window.studio.mode = tools::Mode::Shuffle;
    window.pick(0.5, 0);
    window.studio.action(Action::Duplicate);
    window.studio.span = None;
    window.studio.selection = Some((0, 0));
    window.studio.action(Action::Delete);
    window.studio.selection = Some((0, 0));
    window.frame(vec![]);
    window.studio.action(Action::Recall(0));
    assert_eq!(window.clips(0), WHOLE);
    assert_eq!(restored(&mut window), None);
    Ok(())
}
#[test]
fn zooming_selects_nothing() -> Result<()> {
    let mut w = Window::new()?;
    w.pick(0.5, 0);
    let before = (w.studio.paste_target, w.studio.selection);
    let zoom = w.studio.zoom;
    w.studio.tool = tools::Tool::Zoom;
    w.pick(0.5, 1);
    assert_ne!(w.studio.zoom, zoom);
    assert_eq!((w.studio.paste_target, w.studio.selection), before);
    Ok(())
}
