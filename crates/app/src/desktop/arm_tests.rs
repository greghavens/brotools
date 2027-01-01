//! Presses on the real controls of both windows.
use super::*;
use egui::{Event, Modifiers, PointerButton, Pos2, RawInput, epaint::Shape};

struct Window {
    ctx: egui::Context,
    studio: Studio,
    time: f64,
    _dir: tempfile::TempDir,
}
impl Window {
    /// Two mono tracks, a stereo one and an effect return.
    fn new(view: mix::View) -> Result<Self> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("Arm.brotools");
        let pan = |left, right| {
            Some(brotools_engine::Pan {
                left,
                right,
                center: 0.,
            })
        };
        let mut doc = blank();
        for (name, pan) in [
            ("Kick", pan(0., None)),
            ("Snare", pan(0., None)),
            ("Keys", pan(-1., Some(1.))),
        ] {
            let mut track = Track::auxiliary(name.into());
            track.routing.auxiliary = false;
            track.pan = pan;
            doc.tracks.push(track);
        }
        doc.tracks.push(Track::auxiliary("Verb".into()));
        doc.save_new(&path)?;
        let mut studio = Studio {
            view,
            ..Default::default()
        };
        studio.run(Action::Open(path))?;
        // Never look for real devices.
        studio.io.defaults.input = 4;
        studio.io.scanned = true;
        Ok(Self {
            ctx: egui::Context::default(),
            studio,
            time: 0.,
            _dir: dir,
        })
    }
    fn frame(&mut self, modifiers: Modifiers, events: Vec<Event>) -> egui::FullOutput {
        self.time += 0.25;
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1400., 900.))),
            time: Some(self.time),
            modifiers,
            events,
            ..Default::default()
        };
        let studio = &mut self.studio;
        self.ctx.clone().run(input, |ctx| {
            studio.shortcuts(ctx);
            egui::CentralPanel::default().show(ctx, |ui| match studio.view {
                mix::View::Edit => studio.timeline(ui),
                mix::View::Mix => studio.mix_window(ui),
            });
        })
    }
    /// Where the control with this name is on the nth track that shows it.
    fn find(&mut self, name: &str, nth: usize) -> Pos2 {
        let named = |ctx: &egui::Context, on| {
            ctx.all_styles_mut(|s| s.debug.show_interactive_widgets = on);
        };
        named(&self.ctx, true);
        self.frame(Modifiers::NONE, vec![]);
        self.frame(Modifiers::NONE, vec![]);
        named(&self.ctx, false);
        let mut found = self.ctx.viewport(|v| {
            let all = &v.prev_pass.widgets;
            let rects = all.layers().flat_map(|(_, rects)| rects);
            let ours = rects.filter(|r| {
                let info = all.info(r.id);
                info.is_some_and(|i| i.label.as_deref() == Some(name))
            });
            ours.map(|r| r.rect.center()).collect::<Vec<_>>()
        });
        found.sort_by(|a, b| (a.y, a.x).partial_cmp(&(b.y, b.x)).unwrap());
        *found.get(nth).unwrap_or_else(|| panic!("no {name}"))
    }
    fn click(&mut self, pos: Pos2, modifiers: Modifiers) {
        self.frame(modifiers, vec![Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            let button = Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers,
            };
            self.frame(modifiers, vec![button]);
        }
    }
    fn press(&mut self, name: &str, nth: usize, modifiers: Modifiers) {
        let at = self.find(name, nth);
        self.click(at, modifiers);
    }
    fn words(&mut self) -> Vec<(String, Pos2)> {
        let out = self.frame(Modifiers::NONE, vec![]);
        let shown = out.shapes.iter().filter_map(|s| match &s.shape {
            Shape::Text(t) => Some((t.galley.text().into(), t.pos + t.galley.size() / 2.)),
            _ => None,
        });
        shown.collect()
    }
    fn choose(&mut self, track: usize, input: &str) {
        self.press("Input", track, Modifiers::NONE);
        self.words();
        let words = self.words();
        let at = words.iter().rfind(|w| w.0 == input).expect("the input").1;
        self.click(at, Modifiers::NONE);
    }
    fn key(&mut self, modifiers: Modifiers, key: egui::Key) {
        let event = Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        };
        self.frame(modifiers, vec![event]);
    }
    fn armed(&self) -> Vec<usize> {
        (0..9).filter(|&i| self.studio.arm.has(i)).collect()
    }
    fn input(&self, i: usize) -> Option<Input> {
        self.studio.doc.as_ref().unwrap().tracks[i].input
    }
}
const BOTH: [mix::View; 2] = [mix::View::Edit, mix::View::Mix];
const SAFE: Modifiers = Modifiers::COMMAND;

#[test]
fn clicks_arm_one_track_all_tracks_or_the_picked_one() -> Result<()> {
    for view in BOTH {
        let mut w = Window::new(view)?;
        let record = "Record Enable";
        w.press(record, 1, Modifiers::NONE);
        w.press(record, 0, Modifiers::NONE);
        assert_eq!(w.armed(), [0, 1]);
        // From an armed track, all are put out.
        w.press(record, 0, Modifiers::ALT);
        assert!(w.armed().is_empty());
        // The effect return has nothing to record.
        w.press(record, 0, Modifiers::ALT);
        assert_eq!(w.armed(), [0, 1, 2]);
        w.studio.paste_target = Some(2);
        w.press(record, 0, Modifiers::ALT | Modifiers::SHIFT);
        assert_eq!(w.armed(), [0, 1]);
        w.press(record, 3, Modifiers::NONE);
        assert_eq!(w.armed(), [0, 1]);
        assert!(!w.studio.dirty());
    }
    Ok(())
}
#[test]
fn an_armed_button_never_looks_like_the_others() -> Result<()> {
    for view in BOTH {
        let mut w = Window::new(view)?;
        let record = "Record Enable";
        w.press(record, 0, Modifiers::NONE);
        w.press(record, 2, Modifiers::NONE);
        assert_eq!(w.armed(), [0, 2]);
        let places = [0, 1, 2].map(|i| w.find(record, i));
        w.click(pos2(1390., 890.), Modifiers::NONE);
        let mut faces = BTreeSet::new();
        // All of a second, four frames of it.
        for _ in 0..4 {
            let out = w.frame(Modifiers::NONE, vec![]);
            let [kick, snare, keys] = places.map(|at| face(&out, at));
            assert!(kick == keys && kick != snare && snare == FACE.to_array());
            faces.insert(kick);
        }
        assert_eq!(faces.len(), 2, "it flashes");
    }
    Ok(())
}
#[test]
fn track_punch_has_its_own_lights_and_menu() -> Result<()> {
    for view in BOTH {
        let mut w = Window::new(view)?;
        w.key(Modifiers::COMMAND | Modifiers::SHIFT, egui::Key::T);
        assert!(w.studio.tape.mode == live::Mode::Track);
        // The menu makes a track ready without arming it.
        let at = w.find("Record Enable", 0);
        w.frame(Modifiers::NONE, vec![Event::PointerMoved(at)]);
        for pressed in [true, false] {
            let button = Event::PointerButton {
                pos: at,
                button: PointerButton::Secondary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            w.frame(Modifiers::NONE, vec![button]);
        }
        w.words();
        let words = w.words();
        let item = words.iter().find(|w| w.0 == "TrackPunch Enable");
        let item = item.expect("the menu").1;
        w.click(item, Modifiers::NONE);
        assert!(w.armed().is_empty());
        assert_eq!(w.studio.arm.punchable(), [0].into());
        w.press("Record Enable", 1, Modifiers::NONE);
        assert_eq!(
            (w.armed(), w.studio.arm.punchable()),
            (vec![1], [0, 1].into())
        );
        let places = [0, 1, 2].map(|i| w.find("Record Enable", i));
        w.click(pos2(1390., 890.), Modifiers::NONE);
        let mut faces = BTreeSet::new();
        for _ in 0..4 {
            let out = w.frame(Modifiers::NONE, vec![]);
            let [kick, snare, keys] = places.map(|at| face(&out, at));
            assert_eq!((kick, keys), (toolbar::BLUE.to_array(), FACE.to_array()));
            faces.insert(snare);
        }
        assert_eq!(faces, [toolbar::BLUE, RED].map(|c| c.to_array()).into());
        // A safe track is neither.
        w.press("Record Enable", 0, SAFE);
        assert_eq!(w.studio.arm.punchable(), [1].into());
        w.key(Modifiers::COMMAND | Modifiers::SHIFT, egui::Key::T);
        assert!(w.studio.tape.mode == live::Mode::Normal);
    }
    Ok(())
}
#[test]
fn the_menu_shows_what_the_picked_tracks_will_do() -> Result<()> {
    let w = Window::new(mix::View::Edit)?;
    let mut arm = w.studio.arm.clone();
    let doc = w.studio.doc.as_ref().unwrap();
    let both = BTreeSet::from([0, 1]);
    assert_eq!(arm.picked_punch(doc, &both), Some([false; 2]));
    assert_eq!(arm.picked_punch(doc, &BTreeSet::new()), None);
    // The first one is on, so a click turns both off, also on the second.
    arm.press(doc, 0, &both, Press::Punch(Reach::One), true)?;
    assert_eq!(arm.picked_punch(doc, &both), Some([true, true]));
    arm.press(doc, 1, &both, Press::Punch(Reach::Picked), true)?;
    assert_eq!(arm.picked_punch(doc, &both), Some([false; 2]));
    arm.press(doc, 1, &both, Press::Punch(Reach::One), true)?;
    assert_eq!(arm.picked_punch(doc, &both), Some([false, true]));
    arm.press(doc, 1, &both, Press::Punch(Reach::Picked), true)?;
    assert_eq!(arm.picked_punch(doc, &both), Some([true, false]));
    Ok(())
}
/// The colour of the button there.
fn face(out: &egui::FullOutput, at: Pos2) -> [u8; 4] {
    let small = |r: Rect| r.contains(at) && r.width() < 30.;
    let mut fills = out.shapes.iter().filter_map(|s| match &s.shape {
        Shape::Rect(r) if small(r.rect) && r.fill.a() > 0 => Some(r.fill),
        _ => None,
    });
    fills.next_back().expect("a face").to_array()
}
#[test]
fn a_safe_track_cannot_be_armed() -> Result<()> {
    for view in BOTH {
        let mut w = Window::new(view)?;
        let record = "Record Enable";
        w.press(record, 1, Modifiers::NONE);
        w.press(record, 1, SAFE);
        assert!(w.armed().is_empty());
        w.press(record, 1, Modifiers::NONE);
        assert!(w.armed().is_empty());
        w.press(record, 0, Modifiers::ALT);
        assert_eq!(w.armed(), [0, 2]);
        w.press(record, 1, SAFE);
        w.press(record, 1, Modifiers::NONE);
        assert_eq!(w.armed(), [0, 1, 2]);
        w.press(record, 0, SAFE | Modifiers::ALT);
        assert!(w.armed().is_empty());
        assert!((0..3).all(|i| w.studio.arm.lamp(i, None).safe));
    }
    Ok(())
}
#[test]
fn the_input_menu_fits_the_track_and_can_be_undone() -> Result<()> {
    for view in BOTH {
        let mut w = Window::new(view)?;
        let saved = std::fs::read_to_string(&w.studio.path)?;
        assert!(!saved.contains("\"input\""));
        w.press("Input", 0, Modifiers::NONE);
        w.words();
        let shown = w.words().into_iter().map(|t| t.0);
        let shown = shown.filter(|t| t.starts_with("In ")).collect::<Vec<_>>();
        assert_eq!(shown, ["In 1", "In 2", "In 3", "In 4"]);
        w.click(pos2(1300., 850.), Modifiers::NONE);
        w.choose(0, "In 3");
        w.choose(2, "In 3–4");
        let input = |first, stereo| Some(Input { first, stereo });
        assert_eq!([w.input(0), w.input(2)], [input(2, false), input(2, true)]);
        // Saved with the track, and read back.
        let copy = w._dir.path().join("Copy.brotools");
        w.studio.commit_pending_mix();
        w.studio.doc.as_ref().unwrap().save_new(&copy)?;
        assert_eq!(Some(Session::load(&copy)?), w.studio.doc);
        w.studio.run(Action::Undo(false))?;
        assert_eq!([w.input(0), w.input(2)], [input(2, false), None]);
        w.studio.run(Action::Undo(false))?;
        assert!(!w.studio.dirty());
    }
    Ok(())
}
#[test]
fn keys_reach_the_picked_track_and_the_armed_ones() -> Result<()> {
    let mut w = Window::new(mix::View::Edit)?;
    w.studio.pick(1);
    w.key(Modifiers::SHIFT, egui::Key::R);
    w.key(Modifiers::SHIFT, egui::Key::I);
    assert_eq!(w.armed(), [1]);
    let inputs = |w: &Window| [0, 1, 2].map(|i| w.studio.arm.lamp(i, None).input);
    assert_eq!(inputs(&w), [false, true, false]);
    w.press("Record Enable", 0, Modifiers::NONE);
    w.key(Modifiers::ALT, egui::Key::K);
    assert_eq!(inputs(&w), [true, true, false]);
    w.key(Modifiers::ALT, egui::Key::K);
    assert_eq!(inputs(&w), [false; 3]);
    w.press("Input Monitor", 2, Modifiers::ALT);
    assert_eq!(inputs(&w), [true; 3]);
    Ok(())
}
#[test]
fn lights_follow_their_tracks_through_edits_and_undo() -> Result<()> {
    let mut w = Window::new(mix::View::Edit)?;
    w.press("Record Enable", 1, Modifiers::NONE);
    w.press("Input Monitor", 2, Modifiers::NONE);
    w.press("Record Enable", 0, SAFE);
    let lit = |w: &Window| {
        let lamp = |i| w.studio.arm.lamp(i, None);
        let find = |f: fn(Lamp) -> bool| (0..9).find(|&i| f(lamp(i)));
        [find(|l| l.safe), find(|l| l.on), find(|l| l.input)]
    };
    assert_eq!(lit(&w), [Some(0), Some(1), Some(2)]);
    let before = w.studio.doc.clone().unwrap();
    let mut next = before.clone();
    next.tracks.rotate_right(1);
    let (path, pool) = (w.studio.path.clone(), w.studio.pool.clone());
    w.studio.refresh(next, path.clone(), pool.clone())?;
    w.studio.history.record(before);
    assert_eq!(lit(&w), [Some(1), Some(2), Some(3)]);
    w.studio.run(Action::Undo(false))?;
    assert_eq!(lit(&w), [Some(0), Some(1), Some(2)]);
    let mut fewer = w.studio.doc.clone().unwrap();
    fewer.tracks.remove(1);
    w.studio.refresh(fewer, path.clone(), pool)?;
    assert_eq!(lit(&w), [Some(0), None, Some(1)]);
    w.studio.doc = w.studio.saved.clone();
    w.studio.run(Action::Open(path))?;
    Ok(())
}
#[test]
fn a_control_surface_arms_the_same_tracks() -> Result<()> {
    let mut w = Window::new(mix::View::Edit)?;
    w.studio.arm(1, Press::Record(Reach::One));
    let state = w.studio.shown();
    let arm = state.tracks.iter().map(|t| t.arm).collect::<Vec<_>>();
    assert_eq!(arm, [false, true, false, false]);
    Ok(())
}
#[test]
fn the_picked_track_decides_which_way_a_click_turns() -> Result<()> {
    let picked = Modifiers::ALT | Modifiers::SHIFT;
    for view in BOTH {
        let mut w = Window::new(view)?;
        w.press("Record Enable", 0, picked);
        assert!(w.armed().is_empty());
        w.press("Record Enable", 1, Modifiers::NONE);
        w.studio.paste_target = Some(1);
        w.press("Record Enable", 0, picked);
        assert!(w.armed().is_empty());
        w.press("Input Monitor", 1, Modifiers::NONE);
        w.press("Input Monitor", 0, picked);
        assert!(!w.studio.arm.lamp(1, None).input);
        w.press("Record Enable", 0, SAFE);
        w.press("Record Enable", 0, picked | SAFE);
        assert!((0..2).all(|i| w.studio.arm.lamp(i, None).safe));
    }
    // Playback stops tracks from being armed, never from being put out.
    let w = Window::new(mix::View::Edit)?;
    let doc = w.studio.doc.unwrap();
    let mut arm = Arm::default();
    let one = Press::Record(Reach::Picked);
    arm.press(&doc, 0, &BTreeSet::from([1]), one, true)?;
    arm.press(&doc, 0, &BTreeSet::from([1]), one, false)?;
    assert!(!arm.has(1));
    assert!(
        arm.press(&doc, 0, &BTreeSet::from([1]), one, false)
            .is_err()
    );
    Ok(())
}
#[test]
fn keys_reach_the_track_of_the_picked_clip() -> Result<()> {
    let mut w = Window::new(mix::View::Edit)?;
    (w.studio.selection, w.studio.paste_target) = (Some((1, 0)), None);
    w.key(Modifiers::SHIFT, egui::Key::R);
    assert_eq!(w.armed(), [1]);
    Ok(())
}
#[test]
fn lights_tell_tracks_of_one_name_apart_by_their_kind() -> Result<()> {
    let mut w = Window::new(mix::View::Edit)?;
    let mut doc = w.studio.doc.clone().unwrap();
    doc.tracks.truncate(1);
    doc.tracks.insert(0, Track::auxiliary("Kick".into()));
    let (path, pool) = (w.studio.path.clone(), w.studio.pool.clone());
    w.studio.refresh(doc.clone(), path.clone(), pool.clone())?;
    w.studio.arm(1, Press::Safe(Reach::One));
    let mut fewer = doc.clone();
    fewer.tracks.remove(0);
    w.studio.refresh(fewer, path, pool)?;
    w.studio.history.record(doc);
    assert!(w.studio.arm.lamp(0, None).safe);
    w.studio.run(Action::Undo(false))?;
    assert!(w.studio.arm.lamp(1, None).safe && !w.studio.arm.lamp(0, None).safe);
    Ok(())
}
#[test]
fn a_mono_track_keeps_single_inputs_whatever_its_clips() -> Result<()> {
    let w = Window::new(mix::View::Edit)?;
    let mut track = w.studio.doc.unwrap().tracks.remove(0);
    let clip = serde_json::json!({
        "media": "a.wav", "right": {"media": "b.wav"},
        "start": 0, "offset": 0, "frames": 1, "gain": 1.0
    });
    track.clips.push(serde_json::from_value(clip)?);
    assert_eq!(stereo(&track), Some(false));
    track.pan = None;
    assert_eq!(stereo(&track), Some(true));
    track.clips.clear();
    assert_eq!(stereo(&track), None);
    Ok(())
}
#[test]
fn a_finished_scan_without_inputs_is_not_repeated() -> Result<()> {
    let mut w = Window::new(mix::View::Edit)?;
    w.studio.io.defaults.input = 0;
    w.press("Input", 0, Modifiers::NONE);
    w.words();
    assert!(w.studio.io.pending.is_none());
    assert!(w.words().iter().any(|t| t.0 == "No inputs found"));
    w.studio.io.scanned = false;
    assert_eq!(w.studio.io.width(true), None);
    Ok(())
}
#[test]
fn the_menu_sets_what_the_key_turns() -> Result<()> {
    let w = Window::new(mix::View::Edit)?;
    let doc = w.studio.doc.as_ref().unwrap();
    let mut arm = Arm::default();
    assert_eq!(arm.any(), [false; 2]);
    arm.press(doc, 0, &BTreeSet::new(), Press::Record(Reach::One), true)?;
    arm.press(doc, 1, &BTreeSet::new(), Press::Record(Reach::One), true)?;
    arm.press(doc, 1, &BTreeSet::new(), Press::Input(Reach::One), true)?;
    for (only, any) in [(true, true), (true, true), (false, false)] {
        arm.set_input(only);
        assert_eq!(arm.any(), [true, any]);
        assert!([0, 1].iter().all(|&i| arm.lamp(i, None).input == only));
    }
    Ok(())
}
#[test]
fn only_an_unknown_device_is_looked_for() -> Result<()> {
    let doc = Window::new(mix::View::Edit)?.studio.doc.unwrap();
    for (width, looks) in [(None, true), (Some(0), false), (Some(4), false)] {
        let ctx = egui::Context::default();
        let place = Rect::from_min_size(Pos2::ZERO, vec2(80., 20.));
        let mut asked = None;
        for pressed in [None, Some(true), Some(false)] {
            let pos = place.center();
            let button = |pressed| Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            let events = [Event::PointerMoved(pos)]
                .into_iter()
                .chain(pressed.map(button));
            let input = RawInput {
                events: events.collect(),
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    asked = source(ui, place, &doc, 0, width).or(asked.take());
                });
            });
        }
        assert_eq!(matches!(asked, Some(Choice::Scan)), looks, "{width:?}");
    }
    Ok(())
}
#[test]
fn a_picked_track_that_cannot_record_asks_nothing_during_playback() -> Result<()> {
    let w = Window::new(mix::View::Edit)?;
    let doc = w.studio.doc.as_ref().unwrap();
    let mut arm = Arm::default();
    // The fourth track is an effect return.
    arm.press(
        doc,
        0,
        &BTreeSet::from([3]),
        Press::Record(Reach::Picked),
        false,
    )?;
    assert!(!arm.has(0) && !arm.has(3));
    Ok(())
}
#[test]
fn only_active_audio_tracks_are_ever_armed() -> Result<()> {
    for view in BOTH {
        let mut w = Window::new(view)?;
        let doc = w.studio.doc.as_mut().unwrap();
        // Behind the tracks: 4 folder, 5 the inactive one in it, 6 VCA, 7 routing folder.
        let folder = doc.add_folder("Drums", 4, false)?;
        let mut idle = doc.tracks[0].clone();
        idle.name = "Tom".into();
        idle.props.within = doc.tracks[folder].props.folder.map(|f| f.id);
        doc.tracks.push(idle);
        doc.add_vca("VCA", 6)?;
        doc.add_folder("Bus", 7, true)?;
        doc.tracks[folder].props.inactive = true;
        for i in 4..8 {
            let size = 60.;
            w.studio.heights.insert(i, size);
        }
        let record = "Record Enable";
        w.press(record, 0, Modifiers::ALT);
        assert_eq!(w.armed(), [0, 1, 2]);
        w.press("Input Monitor", 0, Modifiers::ALT);
        w.press(record, 0, SAFE | Modifiers::ALT);
        let lamp = |w: &Window, i| w.studio.arm.lamp(i, None);
        assert!((0..3).all(|i| lamp(&w, i).input && lamp(&w, i).safe));
        assert!((3..8).all(|i| !lamp(&w, i).input && !lamp(&w, i).safe));
        for i in 3..8 {
            w.studio.paste_target = Some(i);
            w.key(Modifiers::SHIFT, egui::Key::R);
            w.key(Modifiers::SHIFT, egui::Key::I);
            w.studio.arm(i, Press::Record(Reach::One));
        }
        assert!(w.armed().is_empty() && !lamp(&w, 5).input);
        // The VCA adds one Input Monitor. Folders have neither button.
        w.find("Solo", 7);
        w.find(record, 4);
        let shown = w.ctx.viewport(|v| {
            let all = &v.prev_pass.widgets;
            let rects = all.layers().flat_map(|(_, rects)| rects);
            let names = rects.filter_map(|r| all.info(r.id)?.label.clone());
            let names = names.collect::<Vec<_>>();
            let named = |n: &str| names.iter().filter(|l| *l == n).count();
            [named(record), named("Input Monitor"), named("Solo")]
        });
        assert_eq!(shown, [5, 6, 8]);
        // One that is made inactive is put out.
        w.press(record, 1, SAFE | Modifiers::ALT);
        w.press(record, 0, Modifiers::NONE);
        assert_eq!(w.armed(), [0]);
        let mut next = w.studio.doc.clone().unwrap();
        next.tracks[0].props.inactive = true;
        let places = (0..8).map(Some).collect::<Vec<_>>();
        w.studio.arm.follow(&places, &next);
        assert!(w.armed().is_empty());
    }
    Ok(())
}
#[test]
fn vca_input_limits_alt_to_its_audio_members_in_both_windows() -> Result<()> {
    for view in [mix::View::Edit, mix::View::Mix] {
        let mut w = Window::new(view)?;
        let mut doc = w.studio.doc.clone().unwrap();
        let vca = doc.add_vca("Drums", 0)?;
        assert_eq!(vca, 0);
        doc.put_group(
            brotools_engine::Group::new(1, "Kit"),
            &[1, 2].into(),
            None,
            false,
        )?;
        doc.assign_vca(vca, Some(1), false)?;
        w.studio
            .refresh(doc, w.studio.path.clone(), w.studio.pool.clone())?;
        w.press("Input Monitor", 0, Modifiers::NONE);
        assert!(w.studio.arm.only().is_empty());
        w.press("Input Monitor", 0, Modifiers::ALT);
        assert_eq!(w.studio.arm.only(), &[1, 2].into());
        assert!(w.armed().is_empty());
        w.press("Input Monitor", 0, Modifiers::ALT);
        assert!(w.studio.arm.only().is_empty());
        w.studio.arm.on.insert(1);
        w.studio.preferences.usual.direct_style = true;
        w.press("Input Monitor", 0, Modifiers::NONE);
        assert_eq!(w.studio.arm.only(), &[1].into());
        let words = w.words();
        assert!(words.iter().any(|(s, _)| s == "D"));
        assert!(words.iter().any(|(s, _)| s == "P"));
        w.press("Input Monitor", 0, Modifiers::ALT);
        assert_eq!(w.studio.arm.only(), &[1, 2].into());
        w.press("Input Monitor", 0, Modifiers::NONE);
        assert_eq!(w.studio.arm.only(), &[2].into());
        assert_eq!(w.armed(), [1]);
    }
    Ok(())
}
#[test]
fn a_mix_group_can_share_the_buttons() -> Result<()> {
    use brotools_engine::Group;
    let mut w = Window::new(mix::View::Edit)?;
    let doc = w.studio.doc.as_mut().unwrap();
    let mut group = Group::new(1, "Kit");
    group.attributes = Some([Attribute::Record].into());
    doc.put_group(group, &[0, 1].into(), None, false)?;
    w.press("Record Enable", 0, start::START);
    assert_eq!(w.armed(), [0]);
    w.press("Record Enable", 0, start::START);
    assert!(w.armed().is_empty());
    w.press("Record Enable", 0, Modifiers::NONE);
    assert_eq!(w.armed(), [0, 1]);
    // Input was not among what they share.
    w.press("Input Monitor", 0, Modifiers::NONE);
    assert_eq!(w.studio.arm.only(), &[0].into());
    w.press("Record Enable", 1, Modifiers::NONE);
    assert!(w.armed().is_empty());
    Ok(())
}
#[test]
fn an_inactive_track_does_not_arm_its_group() -> Result<()> {
    use brotools_engine::Group;
    let mut w = Window::new(mix::View::Edit)?;
    let doc = w.studio.doc.as_mut().unwrap();
    let mut group = Group::new(1, "Kit");
    group.attributes = Some([Attribute::Record, Attribute::Input].into());
    doc.put_group(group, &[0, 1].into(), None, false)?;
    doc.tracks[0].props.inactive = true;
    for how in [Press::Record(Reach::One), Press::Input(Reach::One)] {
        w.studio.arm(0, how);
        assert_eq!(w.studio.arm.any(), [false; 2]);
        // From the other one it works, and leaves out the inactive one.
        w.studio.arm(1, how);
        let lamp = |i| w.studio.arm.lamp(i, None);
        assert!((lamp(1).on || lamp(1).input) && !lamp(0).on && !lamp(0).input);
        w.studio.arm(0, how);
        w.studio.arm(1, how);
        assert_eq!(w.studio.arm.any(), [false; 2]);
    }
    Ok(())
}
#[test]
fn a_pair_with_an_inactive_side_is_not_armed() -> Result<()> {
    let mut w = Window::new(mix::View::Edit)?;
    let doc = w.studio.doc.as_mut().unwrap();
    for (i, side) in [(0, 1), (1, 2)] {
        doc.tracks[i].take = Some(brotools_engine::Take {
            group: 1,
            lane: 0,
            side,
        });
    }
    let record = "Record Enable";
    w.press(record, 0, Modifiers::NONE);
    assert_eq!(w.armed(), [0, 1]);
    // Out together, once either goes.
    let mut next = w.studio.doc.clone().unwrap();
    next.tracks[1].props.inactive = true;
    w.studio
        .arm
        .follow(&(0..4).map(Some).collect::<Vec<_>>(), &next);
    assert!(w.armed().is_empty());
    w.studio.doc = Some(next);
    w.press(record, 0, Modifiers::NONE);
    w.press(record, 0, Modifiers::ALT);
    assert_eq!(w.armed(), [2]);
    Ok(())
}
#[test]
fn a_frozen_track_records_nothing() -> Result<()> {
    let mut w = Window::new(mix::View::Edit)?;
    let record = "Record Enable";
    w.press(record, 0, Modifiers::ALT);
    assert_eq!(w.armed(), [0, 1, 2]);
    let mut next = w.studio.doc.clone().unwrap();
    next.tracks[1].frozen = Some(Box::new(brotools_engine::Frozen {
        more: vec![],
        made: 1,
        lead: 0,
        shift: 0,
        inserts: 0,
        clips: vec![],
    }));
    let places = (0..4).map(Some).collect::<Vec<_>>();
    w.studio.arm.follow(&places, &next);
    assert_eq!(w.armed(), [0, 2]);
    w.studio.doc = Some(next);
    w.press(record, 1, Modifiers::NONE);
    w.press("Input Monitor", 1, Modifiers::NONE);
    assert!(!w.studio.arm.has(1) && !w.studio.arm.lamp(1, None).input);
    Ok(())
}

/// The window with two tracks of notes behind the others.
fn with_notes(view: mix::View) -> Result<Window> {
    let mut w = Window::new(view)?;
    let doc = w.studio.doc.as_mut().unwrap();
    for name in ["Piano", "Bass"] {
        let mut track = Track::auxiliary(name.into());
        track.routing.auxiliary = false;
        track.midi = Some(brotools_engine::midi::MidiTrack::empty(960, name));
        doc.tracks.push(track);
    }
    // Room for all of them.
    for i in 0..6 {
        w.studio.heights.insert(i, 60.);
    }
    arm::show_boards(&w.ctx, &["Left".into(), "Right".into()]);
    Ok(w)
}
fn listen(w: &Window, i: usize) -> &Listen {
    &w.studio.doc.as_ref().unwrap().tracks[i].props.listen
}
#[test]
fn monitoring_alignment_follows_the_track_and_keeps_input_on() -> Result<()> {
    for view in BOTH {
        let mut w = with_notes(view)?;
        let both = Modifiers::COMMAND | Modifiers::MAC_CMD | start::START;
        w.press("Input Monitor", 4, Modifiers::NONE);
        w.press("Input Monitor", 4, both);
        let a = &w.studio.arm;
        assert!(a.lamp(4, None).input);
        assert_eq!(a.aligned, [4].into());
        assert!(a.keys.is_empty());
        w.studio.press_arm(0, Press::Timing(Reach::Every))?;
        assert_eq!(w.studio.arm.aligned, [0, 1, 2, 4].into());
        assert!(w.studio.arm.only().is_empty());
        let doc = w.studio.doc.as_ref().unwrap();
        let mut moved = w.studio.arm.clone();
        moved.follow(&[Some(1), None, None, None, Some(5), None], doc);
        assert_eq!(moved.aligned, [1, 5].into());
        w.press("Input Monitor", 4, both);
        assert!(w.studio.arm.lamp(4, None).input);
        assert_eq!(w.studio.arm.aligned, [0, 1, 2].into());
    }
    Ok(())
}
#[test]
fn tracks_of_notes_arm_beside_the_others() -> Result<()> {
    for view in BOTH {
        let mut w = with_notes(view)?;
        let saved = serde_json::to_string(&w.studio.doc)?;
        let record = "Record Enable";
        w.press(record, 4, Modifiers::NONE);
        // No audio recorder ever hears of them.
        assert!(w.armed().is_empty());
        assert_eq!(w.studio.arm.keys(), &[4].into());
        assert!(w.studio.arm.lamp(4, None).on);
        w.press(record, 4, Modifiers::NONE);
        assert!(w.studio.arm.keys().is_empty());
        w.press(record, 0, Modifiers::ALT);
        assert_eq!(w.armed(), [0, 1, 2]);
        assert_eq!(w.studio.arm.keys(), &[4, 5].into());
        // A safe track is put out and stays so.
        w.press(record, 5, SAFE);
        assert_eq!(w.studio.arm.keys(), &[4].into());
        w.press(record, 5, Modifiers::NONE);
        assert_eq!(w.studio.arm.keys(), &[4].into());
        w.press(record, 4, Modifiers::ALT);
        assert!(w.armed().is_empty() && w.studio.arm.keys().is_empty());
        // The picked one answers for a click on another.
        w.studio.paste_target = Some(4);
        w.press(record, 0, Modifiers::ALT | Modifiers::SHIFT);
        assert_eq!(w.studio.arm.keys(), &[4].into());
        assert!(w.armed().is_empty());
        // They play their keyboards, and are in no Input Only.
        let monitor = "Input Monitor";
        let lit = |w: &Window| {
            (0..6)
                .filter(|&i| w.studio.arm.lamp(i, None).input)
                .collect::<Vec<_>>()
        };
        w.press(monitor, 4, Modifiers::NONE);
        assert_eq!((lit(&w), w.studio.arm.only().len()), (vec![4], 0));
        w.press(monitor, 4, Modifiers::NONE);
        assert!(lit(&w).is_empty());
        // One click can be for tracks of both kinds.
        w.press(monitor, 4, Modifiers::ALT);
        let all = lit(&w);
        assert!(all.contains(&0) && all.contains(&4), "{all:?}");
        assert!(!w.studio.arm.only().contains(&4));
        w.press(monitor, 4, Modifiers::ALT);
        assert!(!w.studio.arm.any()[1]);
        // The one that is only selected has a weaker light.
        w.studio.preferences.monitor = true;
        for (track, color) in [(4, arm::DIM), (0, arm::DIM)] {
            w.studio.choose([track].into());
            w.frame(Modifiers::NONE, vec![]);
            let at = w.find(monitor, 4);
            let out = w.frame(Modifiers::NONE, vec![]);
            assert_eq!(face(&out, at) == color.to_array(), track == 4);
        }
        w.studio.choose([4].into());
        w.press(monitor, 4, Modifiers::NONE);
        let at = w.find(monitor, 4);
        w.frame(Modifiers::NONE, vec![Event::PointerMoved(pos2(1., 1.))]);
        let out = w.frame(Modifiers::NONE, vec![]);
        assert_eq!(face(&out, at), arm::GREEN.to_array());
        assert_eq!(serde_json::to_string(&w.studio.doc)?, saved);
    }
    Ok(())
}
#[test]
fn only_tracks_of_notes_arm_during_playback() -> Result<()> {
    let w = with_notes(mix::View::Edit)?;
    let doc = w.studio.doc.as_ref().unwrap();
    let mut arm = Arm::default();
    let none = BTreeSet::new();
    let one = Press::Record(Reach::One);
    assert!(arm.press(doc, 0, &none, one, false).is_err());
    arm.press(doc, 4, &none, one, false)?;
    arm.press(doc, 4, &none, Press::Record(Reach::Every), false)?;
    assert!(arm.keys().is_empty());
    // Of all tracks, those that can join in do.
    arm.press(doc, 4, &none, Press::Record(Reach::Every), false)?;
    assert_eq!((arm.any()[0], arm.keys()), (false, &[4, 5].into()));
    Ok(())
}
#[test]
fn armed_tracks_of_notes_follow_their_places() -> Result<()> {
    let w = with_notes(mix::View::Edit)?;
    let mut doc = w.studio.doc.clone().unwrap();
    let mut arm = Arm::default();
    let all = Press::Record(Reach::Every);
    arm.press(&doc, 0, &BTreeSet::new(), all, true)?;
    // The first track goes; then the last one becomes inactive.
    doc.tracks.remove(0);
    let places = [None, Some(0), Some(1), Some(2), Some(3), Some(4)];
    arm.follow(&places, &doc);
    assert_eq!((&arm.on, arm.keys()), (&[0, 1].into(), &[3, 4].into()));
    doc.tracks[4].props.inactive = true;
    let places = (0..5).map(Some).collect::<Vec<_>>();
    arm.follow(&places, &doc);
    assert_eq!(arm.keys(), &[3].into());
    // One that turned into an audio track has to be armed anew.
    doc.tracks[3].midi = None;
    arm.follow(&places, &doc);
    assert!(arm.keys().is_empty() && !arm.has(3));
    Ok(())
}
#[test]
fn a_track_of_notes_chooses_its_keyboard_and_channel() -> Result<()> {
    for view in BOTH {
        let mut w = with_notes(view)?;
        assert!(listen(&w, 4).is_all());
        w.choose(4, "Right");
        w.words();
        let words = w.words();
        let at = words.iter().rfind(|t| t.0 == "Channel 3").unwrap().1;
        w.click(at, Modifiers::NONE);
        let right = Listen {
            port: Some("Right".into()),
            channel: Some(2),
        };
        assert_eq!(listen(&w, 4), &right);
        assert!(listen(&w, 5).is_all());
        assert!(w.words().iter().any(|t| t.0.starts_with("Right")));
        // It is part of the session.
        let doc = w.studio.doc.as_ref().unwrap();
        let text = serde_json::to_string(doc)?;
        let read: Session = serde_json::from_str(&text)?;
        assert_eq!(read.tracks[4].props.listen, right);
        assert_eq!(text.matches("\"listen\"").count(), 1);
        // And stays there while its keyboard is switched off.
        arm::show_boards(&w.ctx, &["Left".into()]);
        w.press("Input", 4, Modifiers::NONE);
        w.words();
        assert!(w.words().iter().any(|t| t.0 == "Right"));
    }
    Ok(())
}
#[test]
fn keys_pass_the_arming_on_to_the_next_track_of_notes() -> Result<()> {
    use egui::Key::{ArrowDown, ArrowUp};
    let mut w = with_notes(mix::View::Edit)?;
    let doc = w.studio.doc.as_mut().unwrap();
    // 4 and 5 play, 6 is audio, 7 and 8 play.
    for like in [0, 4, 4] {
        let mut track = doc.tracks[like].clone();
        track.name = format!("More {}", doc.tracks.len());
        doc.tracks.push(track);
    }
    let keys = |w: &Window| w.studio.arm.keys().iter().copied().collect::<Vec<_>>();
    // Without an armed track there is nothing to pass on.
    w.studio.paste_target = Some(4);
    w.key(Modifiers::COMMAND, ArrowDown);
    assert!(keys(&w).is_empty());
    w.studio.arm(4, Press::Record(Reach::One));
    w.studio.arm(0, Press::Record(Reach::One));
    // The selection stays, so the armed one is what goes on.
    for to in [5, 7, 8, 8] {
        w.key(Modifiers::COMMAND, ArrowDown);
        assert_eq!(keys(&w), [to]);
    }
    assert_eq!((w.studio.paste_target, w.armed()), (Some(4), vec![0]));
    // Past one that is safe and one that is hidden.
    w.studio.arm(7, Press::Safe(Reach::One));
    w.studio.doc.as_mut().unwrap().tracks[5].props.hidden = true;
    w.key(Modifiers::COMMAND, ArrowUp);
    assert_eq!(keys(&w), [4]);
    w.key(Modifiers::COMMAND, ArrowUp);
    assert_eq!(keys(&w), [4]);
    // Of several, the one with the selection.
    w.studio.arm(8, Press::Record(Reach::One));
    w.studio.doc.as_mut().unwrap().tracks[5].props.hidden = false;
    w.key(Modifiers::COMMAND, ArrowDown);
    assert_eq!(keys(&w), [5, 8]);
    w.key(Modifiers::COMMAND, ArrowDown);
    assert_eq!(keys(&w), [5, 8]);
    Ok(())
}
#[test]
fn no_more_than_32_tracks_of_notes_arm() -> Result<()> {
    let w = with_notes(mix::View::Edit)?;
    let mut doc = w.studio.doc.clone().unwrap();
    let mut arm = Arm::default();
    let (none, all) = (BTreeSet::new(), Press::Record(Reach::Every));
    while doc.tracks.len() < 36 {
        doc.tracks.push(doc.tracks[4].clone());
    }
    arm.press(&doc, 0, &none, all, true)?;
    assert_eq!((arm.keys().len(), arm.on.len()), (32, 3));
    arm.press(&doc, 0, &none, all, true)?;
    doc.tracks.push(doc.tracks[4].clone());
    // Refused as a whole.
    assert!(arm.press(&doc, 0, &none, all, true).is_err());
    assert!(arm.keys().is_empty() && arm.on.is_empty());
    Ok(())
}
#[test]
fn monitored_tracks_of_notes_follow_their_places() -> Result<()> {
    let w = with_notes(mix::View::Edit)?;
    let mut doc = w.studio.doc.clone().unwrap();
    let mut arm = Arm::default();
    arm.press(&doc, 4, &BTreeSet::new(), Press::Input(Reach::One), false)?;
    let places = (0..doc.tracks.len()).map(|i| i.checked_sub(1));
    doc.tracks.remove(0);
    arm.follow(&places.collect::<Vec<_>>(), &doc);
    assert_eq!(arm.played(), [3].into());
    // One that cannot play any more is let go.
    doc.tracks[3].props.inactive = true;
    let same = (0..doc.tracks.len()).map(Some).collect::<Vec<_>>();
    arm.follow(&same, &doc);
    assert!(arm.played().is_empty());
    Ok(())
}
#[test]
fn no_more_than_32_tracks_of_notes_are_monitored() -> Result<()> {
    let w = with_notes(mix::View::Edit)?;
    let mut doc = w.studio.doc.clone().unwrap();
    let extra = doc.tracks[4].clone();
    doc.tracks.extend(std::iter::repeat_n(extra, 40));
    let (mut arm, none) = (Arm::default(), BTreeSet::new());
    let every = Press::Input(Reach::Every);
    assert!(arm.press(&doc, 4, &none, every, true).is_err());
    assert_eq!(arm.any(), [false; 2]);
    let some = (10..10 + MOST_KEYS).collect::<BTreeSet<_>>();
    arm.press(&doc, 10, &some, Press::Input(Reach::Picked), true)?;
    assert_eq!(arm.played(), some);
    assert!(
        arm.press(&doc, 4, &none, Press::Input(Reach::One), true)
            .is_err()
    );
    assert_eq!(arm.played(), some);
    Ok(())
}
