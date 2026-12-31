use super::super::tools::tests::{Window, near};
use super::*;
use brotools_engine::{Pan, Side, Take, Track};
use egui::{Event, Modifiers, PointerButton, Pos2};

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
    doc(w).clip_list().into_keys().map(|r| r.0).collect()
}
fn chosen(w: &Window) -> Vec<&str> {
    let all = w.studio.clip_list.chosen.iter();
    all.map(|r| r.0.as_str()).collect()
}

#[test]
fn a_clip_lands_by_the_edit_mode() -> Result<()> {
    let mut w = listed()?;
    let before = doc(&w).clone();
    let to = at(&w, 0.6, 0);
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
    assert!(w.studio.status.contains("holds no audio clips"));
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
    assert!(w.studio.rename_listed(vec![(row, "Dora".into())]).is_err());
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
    click(&mut w, "Anna", Modifiers::NONE)?;
    click(&mut w, "Cleo", Modifiers::COMMAND)?;
    let to = at(&w, 0.2, 0);
    drag(&mut w, "Anna", to)?;
    assert!(w.studio.status.contains("not enough tracks"));
    assert_eq!(doc(&w), &before);
    // On one track they follow each other, and make room together.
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
fn part_of_a_clip_and_another_name_leave_nothing_behind() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.cursor = 12_000;
    w.studio.selection = Some((0, 0));
    w.studio.run(Action::Split)?;
    w.studio.selection = Some((0, 0));
    w.studio.run(Action::Delete)?;
    assert_eq!(w.clips(0).len(), 1);
    assert!(doc(&w).loose.is_empty());
    let named = vec![((1, 0), "Second".to_owned())];
    w.studio
        .run(Action::Command(edits::Command::Rename(named)))?;
    assert!(doc(&w).loose.is_empty());
    assert_eq!(names(&w), ["Second", "one"]);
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
        let doc = w.studio.doc.as_ref().unwrap();
        let rows = w.studio.clip_list.shown(&w.studio.path, doc);
        rows.into_iter().map(|r| r.0.0).collect::<Vec<_>>()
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
