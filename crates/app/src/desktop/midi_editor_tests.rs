//! The real window, driven with the mouse and the keys.
use super::*;
use brotools_engine::{
    Controller,
    midi::{Note, NoteEdit},
};
use egui::{Event, Key, Modifiers, PointerButton, Pos2};

struct Rig {
    studio: Studio,
    ed: Editor,
    ctx: egui::Context,
    time: f64,
    mods: Modifiers,
}
const PPQ: u64 = 480;

fn note(key: u8, tick: u64, length: u64) -> NoteEdit {
    NoteEdit {
        channel: 0,
        key,
        velocity: 90,
        tick,
        length,
    }
}
impl Rig {
    /// Two instruments. The first has these notes and is shown.
    fn new(notes: &[NoteEdit]) -> Self {
        let mut studio = Studio::default();
        studio.add_midi(None).unwrap();
        studio.add_midi(None).unwrap();
        let edits = notes.iter().map(|n| (0, (None, Some(*n)))).collect();
        studio
            .edit_midi(|doc| midi_edit::write(doc, edits))
            .unwrap();
        studio.zoom = 1.;
        studio.history = History::default();
        studio.open_midi_editor(0);
        let ed = studio.editors.open.remove(0);
        let mut rig = Self {
            studio,
            ed,
            ctx: egui::Context::default(),
            time: 0.,
            mods: Modifiers::NONE,
        };
        rig.frame(vec![]);
        rig.frame(vec![]);
        rig
    }
    fn frame(&mut self, events: Vec<Event>) -> egui::FullOutput {
        // Far enough apart that no two clicks are a double click.
        self.time += 0.5;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1130., 640.))),
            time: Some(self.time),
            modifiers: self.mods,
            events,
            ..Default::default()
        };
        let (studio, ed) = (&mut self.studio, &mut self.ed);
        self.ctx.run(input, |ctx| {
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(ctx, |ui| studio.midi_editor(ui, ed));
            studio.midi_editor_keys(ctx, ed);
        })
    }
    fn button(&mut self, pos: Pos2, pressed: bool) {
        let modifiers = self.mods;
        self.frame(vec![Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers,
        }]);
    }
    fn click(&mut self, pos: Pos2) {
        self.frame(vec![Event::PointerMoved(pos)]);
        self.time -= 0.45;
        self.button(pos, true);
        self.time -= 0.45;
        self.button(pos, false);
        self.frame(vec![]);
    }
    fn drag(&mut self, from: Pos2, to: Pos2) {
        self.frame(vec![Event::PointerMoved(from)]);
        self.button(from, true);
        for n in 1..=8 {
            let at = from + (to - from) * (n as f32 / 8.);
            self.frame(vec![Event::PointerMoved(at)]);
        }
        self.button(to, false);
        self.frame(vec![]);
    }
    fn key(&mut self, key: Key, mods: Modifiers) {
        self.mods = mods;
        self.frame(vec![Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: mods,
        }]);
        self.mods = Modifiers::NONE;
        self.frame(vec![]);
    }
    /// The middle of the row of a key, at a tick.
    fn at(&self, tick: u64, key: u8) -> Pos2 {
        let keys = self.studio.keys(&self.ed);
        let row = keys.iter().position(|k| *k == key).unwrap() as f32;
        let top = 37. + 4. * RULER;
        pos2(self.x(tick), top + (row + 0.5 - self.ed.top) * self.ed.high)
    }
    fn x(&self, tick: u64) -> f32 {
        let left = LIST_WIDE + 4. + lanes::HEADER + 1.;
        left + ((tick as f64 - self.ed.from) / PPQ as f64) as f32 * self.ed.wide
    }
    /// A height in the only lane, from nothing to the largest value.
    fn value(&self, part: f32) -> f32 {
        let foot = 640. - BOTTOM;
        let high = self.ed.lanes[0].high;
        foot - 5. - part * (high - 10.)
    }
    fn notes(&self, track: usize) -> Vec<(u8, u64, u64, u8)> {
        let doc = self.studio.doc.as_ref().unwrap();
        let events = roll::events(doc, track);
        let read = |n: &Note| {
            let tick = events[n.on].tick;
            (n.key, tick, events[n.off.unwrap()].tick - tick, n.velocity)
        };
        self.studio.score.notes[track].iter().map(read).collect()
    }
    fn values(&self, kind: Controller) -> Vec<(u64, u16)> {
        let doc = self.studio.doc.as_ref().unwrap();
        doc.tracks[0].midi.as_ref().unwrap().values(kind, 0)
    }
    fn steps(&self) -> usize {
        self.studio.history.done()
    }
}

#[test]
fn dragging_a_note_moves_it_in_one_step() {
    let mut rig = Rig::new(&[note(60, 480, 480), note(64, 480, 480)]);
    let from = rig.at(700, 60);
    let to = rig.at(700 + 250, 62);
    rig.drag(from, to);
    // The start lands on the grid of sixteenths.
    assert_eq!(rig.notes(0), [(64, 480, 480, 90), (62, 720, 480, 90)]);
    assert_eq!(rig.steps(), 1);
    assert_eq!(rig.ed.hand.chosen.len(), 1);
    rig.key(Key::Z, Modifiers::COMMAND);
    assert_eq!(rig.notes(0), [(60, 480, 480, 90), (64, 480, 480, 90)]);
}
#[test]
fn both_ends_of_a_note_trim() {
    let mut rig = Rig::new(&[note(60, 480, 960)]);
    let end = rig.at(1440, 60) - vec2(2., 0.);
    rig.drag(end, end + vec2(60., 0.));
    assert_eq!(rig.notes(0), [(60, 480, 1440, 90)]);
    let start = rig.at(480, 60) + vec2(2., 0.);
    rig.drag(start, start + vec2(30., 0.));
    assert_eq!(rig.notes(0), [(60, 720, 1200, 90)]);
    assert_eq!(rig.steps(), 2);
}
#[test]
fn the_pencil_writes_on_the_chosen_track_only() {
    let mut rig = Rig::new(&[]);
    rig.ed.shown.insert(1);
    rig.ed.pencil = BTreeSet::from([1]);
    rig.key(Key::F10, Modifiers::NONE);
    let place = rig.at(970, 60);
    rig.click(place);
    assert_eq!(rig.notes(1), [(60, 960, 480, 80)]);
    assert!(rig.notes(0).is_empty());
    assert_eq!(rig.steps(), 1);
    // Alt with the pencil erases.
    rig.mods = Modifiers::ALT;
    let place = rig.at(1100, 60);
    rig.click(place);
    rig.mods = Modifiers::NONE;
    assert!(rig.notes(1).is_empty());
}
#[test]
fn a_marquee_chooses_and_delete_removes() {
    let mut rig = Rig::new(&[note(60, 480, 240), note(62, 960, 240), note(70, 2400, 240)]);
    let (from, to) = (rig.at(200, 64), rig.at(1500, 58));
    rig.drag(from, to);
    assert_eq!(rig.ed.hand.chosen.len(), 2);
    assert_eq!(rig.steps(), 0);
    rig.key(Key::Delete, Modifiers::NONE);
    assert_eq!(rig.notes(0), [(70, 2400, 240, 90)]);
    assert_eq!(rig.steps(), 1);
}
#[test]
fn arrows_go_through_notes_and_change_them() {
    let mut rig = Rig::new(&[note(60, 480, 480), note(64, 960, 480)]);
    let place = rig.at(700, 60);
    rig.click(place);
    rig.key(Key::ArrowUp, Modifiers::NONE);
    rig.key(Key::ArrowDown, Modifiers::SHIFT);
    assert_eq!(rig.notes(0)[0], (49, 480, 480, 90));
    rig.key(Key::ArrowUp, Modifiers::COMMAND);
    rig.key(Key::ArrowLeft, Modifiers::ALT);
    assert_eq!(rig.notes(0)[0], (49, 480, 360, 95));
    assert_eq!(rig.steps(), 4);
    rig.key(Key::ArrowRight, Modifiers::NONE);
    rig.key(Key::ArrowUp, Modifiers::ALT);
    assert_eq!(rig.notes(0)[1..], [(64, 960, 480, 90), (65, 960, 480, 90)]);
}
#[test]
fn time_on_the_ruler_copies_notes_with_controllers() {
    let mut rig = Rig::new(&[note(60, 0, 240), note(62, 480, 240), note(64, 1920, 240)]);
    let wheel = Controller::Number(1);
    rig.studio
        .edit_midi(|doc| {
            doc.set_controller(0, wheel, 0, 0..960, &[(0, 10), (480, 90)])?;
            Ok(BTreeSet::new())
        })
        .unwrap();
    let from = pos2(rig.x(0) + 1., 45.);
    rig.drag(from, pos2(rig.x(960), 45.));
    assert_eq!(rig.ed.hand.span, Some(0..960));
    assert_eq!(rig.ed.hand.chosen.len(), 2);
    rig.key(Key::D, Modifiers::COMMAND);
    // The copy begins where the selection ended and leaves the rest alone.
    let keys: Vec<_> = rig.notes(0).iter().map(|n| (n.0, n.1)).collect();
    assert_eq!(
        keys,
        [(60, 0), (62, 480), (60, 960), (62, 1440), (64, 1920)]
    );
    assert_eq!(
        rig.values(wheel),
        [(0, 10), (480, 90), (960, 10), (1440, 90)]
    );
    assert_eq!(rig.ed.hand.span, Some(960..1920));
    let done = rig.steps();
    rig.key(Key::Delete, Modifiers::NONE);
    assert_eq!(rig.values(wheel), [(0, 10), (480, 90)]);
    assert_eq!((rig.notes(0).len(), rig.steps()), (3, done + 1));
}
#[test]
fn pasting_on_another_track_uses_its_pencil() {
    let mut rig = Rig::new(&[note(60, 0, 240)]);
    let place = rig.at(100, 60);
    rig.click(place);
    rig.frame(vec![Event::Copy]);
    rig.ed.shown.insert(1);
    rig.ed.pencil = BTreeSet::from([1]);
    let place = pos2(rig.x(960), 45.);
    rig.click(place);
    rig.frame(vec![Event::Paste("notes".into())]);
    assert_eq!(rig.notes(1), [(60, 960, 240, 90)]);
    assert_eq!(rig.notes(0).len(), 1);
}
#[test]
fn stalks_and_pencil_change_velocities() {
    let mut rig = Rig::new(&[note(60, 480, 240), note(62, 960, 240), note(64, 1440, 240)]);
    let from = pos2(rig.x(480), rig.value(90. / 127.));
    rig.drag(from, pos2(from.x, rig.value(110. / 127.)));
    assert_eq!(rig.notes(0)[0].3, 110);
    assert_eq!(rig.steps(), 1);
    rig.ed.hand.let_go();
    rig.ed.kit = Kit::Pencil;
    rig.ed.shape = Shape::Line;
    let from = pos2(rig.x(480), rig.value(20. / 127.));
    rig.drag(from, pos2(rig.x(1440), rig.value(100. / 127.)));
    let loud: Vec<_> = rig.notes(0).iter().map(|n| n.3).collect();
    assert_eq!(loud, [20, 60, 100]);
    assert_eq!(rig.steps(), 2);
}
#[test]
fn the_pencil_draws_controllers_and_the_trimmer_scales_them() {
    let mut rig = Rig::new(&[note(60, 0, 3840)]);
    let wheel = Controller::Number(1);
    rig.ed.lanes = vec![Lane::new(What::Values(0, wheel, 0))];
    rig.ed.kit = Kit::Pencil;
    rig.ed.shape = Shape::Line;
    let from = pos2(rig.x(480), rig.value(0.));
    rig.drag(from, pos2(rig.x(1440), rig.value(1.)));
    let drawn = rig.values(wheel);
    assert_eq!((drawn[0], *drawn.last().unwrap()), ((480, 0), (1440, 127)));
    assert!(drawn.is_sorted_by_key(|p| p.1) && drawn.len() > 60);
    assert_eq!(rig.steps(), 1);
    rig.ed.hand.span = Some(480..720);
    rig.ed.kit = Kit::Trim;
    let from = pos2(rig.x(600), rig.value(0.5));
    rig.drag(from, pos2(from.x, rig.value(0.5 + 20. / 127.)));
    let now = rig.values(wheel);
    assert_eq!(now[0], (480, 20));
    assert_eq!(now.last(), drawn.last());
    assert_eq!(rig.steps(), 2);
}
#[test]
fn an_impossible_edit_says_so_and_changes_nothing() {
    // One pitch cannot hold a note inside another.
    let mut rig = Rig::new(&[note(60, 0, 1920), note(62, 480, 240)]);
    let (from, to) = (rig.at(600, 62), rig.at(600, 60));
    let before = rig.studio.doc.clone();
    rig.drag(from, to);
    assert_eq!(rig.studio.doc, before);
    assert_eq!(rig.steps(), 0);
    let out = rig.frame(vec![]);
    let shown = out.shapes.iter().any(|s| match &s.shape {
        egui::Shape::Text(t) => t.galley.text().contains("overlap"),
        _ => false,
    });
    assert!(shown, "{}", rig.studio.status);
}
#[test]
fn spot_mode_asks_for_the_place() {
    let mut rig = Rig::new(&[note(60, 480, 240)]);
    rig.key(Key::F3, Modifiers::NONE);
    let place = rig.at(600, 60);
    rig.click(place);
    assert!(rig.studio.editors.spot.is_some());
    rig.frame(vec![]);
    rig.key(Key::A, Modifiers::COMMAND);
    rig.frame(vec![Event::Text("3|1|000".into())]);
    rig.key(Key::Enter, Modifiers::NONE);
    assert_eq!(rig.notes(0), [(60, 2 * 1920, 240, 90)]);
    assert!(rig.studio.editors.spot.is_none());
    assert_eq!(rig.steps(), 1);
}
#[test]
fn notes_split_and_join() {
    let mut rig = Rig::new(&[note(60, 0, 960)]);
    let place = pos2(rig.x(480), 45.);
    rig.click(place);
    rig.key(Key::E, Modifiers::COMMAND);
    assert_eq!(rig.notes(0), [(60, 0, 480, 90), (60, 480, 480, 90)]);
    assert_eq!(rig.ed.hand.chosen.len(), 2);
    rig.studio.midi_command(&mut rig.ed, Do::Consolidate);
    assert_eq!(rig.notes(0), [(60, 0, 960, 90)]);
    assert_eq!(rig.steps(), 2);
}
#[test]
fn mute_and_solo_reach_every_shown_track() {
    let mut rig = Rig::new(&[note(60, 0, 960)]);
    rig.ed.shown.insert(1);
    rig.click(pos2(80., 23.));
    let muted = |rig: &Rig| {
        let doc = rig.studio.doc.as_ref().unwrap();
        doc.tracks.iter().map(|t| t.mute).collect::<Vec<_>>()
    };
    assert_eq!(muted(&rig), [true, true]);
    assert_eq!(rig.steps(), 1);
    rig.studio.solo.alone = true;
    rig.click(pos2(48., 23.));
    assert!(rig.studio.solo.has(0) && rig.studio.solo.has(1));
    rig.click(pos2(48., 23.));
    assert!(!rig.studio.solo.any());
}
#[test]
fn windows_open_once_and_close_with_their_session() {
    let mut rig = Rig::new(&[note(60, 0, 960)]);
    rig.studio.open_midi_editor(0);
    rig.studio.open_midi_editor(1);
    assert_eq!(rig.studio.editors.open.len(), 1);
    assert_eq!(rig.studio.editors.open[0].shown, BTreeSet::from([1]));
    // A track in front of the others keeps every window on its own.
    let mut doc = rig.studio.doc.clone().unwrap();
    doc.tracks
        .insert(0, brotools_engine::Track::auxiliary("Verb".into()));
    let path = rig.studio.path.clone();
    rig.studio
        .refresh(doc, path.clone(), MediaPool::default())
        .unwrap();
    assert_eq!(rig.studio.editors.open[0].shown, BTreeSet::from([2]));
    let other = path.with_file_name("Other.brotools");
    rig.studio
        .refresh(blank(), other, MediaPool::default())
        .unwrap();
    assert!(rig.studio.editors.open.is_empty());
}
#[test]
fn notes_in_the_edit_window_move_too() {
    let mut rig = Rig::new(&[note(60, 960, 960)]);
    let whole = |rig: &mut Rig, events| {
        rig.time += 0.5;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1130., 640.))),
            time: Some(rig.time),
            events,
            ..Default::default()
        };
        let studio = &mut rig.studio;
        rig.ctx.run(input, |ctx| {
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(ctx, |ui| studio.timeline(ui));
            studio.shortcuts(ctx);
        })
    };
    whole(&mut rig, vec![]);
    let left = rig.studio.show.header();
    let wide = 1130. - left - GUTTER;
    let (end, rate) = (rig.studio.end as f32, 48_000.);
    // Half a second is a quarter note.
    let x = |tick: f32| left + tick / PPQ as f32 * rate / 2. / end * wide;
    let y = rig.studio.show.rulers() + tracks::MEDIUM / 2.;
    let from = pos2(x(1440.), y);
    let to = pos2(x(1440. - 480.), y);
    let press = |pos, pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    whole(&mut rig, vec![Event::PointerMoved(from)]);
    whole(&mut rig, vec![press(from, true)]);
    whole(&mut rig, vec![Event::PointerMoved(from.lerp(to, 0.5))]);
    whole(&mut rig, vec![Event::PointerMoved(to)]);
    whole(&mut rig, vec![press(to, false)]);
    let moved = rig.notes(0);
    assert_eq!((moved[0].0, moved[0].2), (60, 960));
    assert!(moved[0].1.abs_diff(480) < 8, "{moved:?}");
    assert_eq!(rig.steps(), 1);
    assert!(rig.studio.span.is_none());
    let key = Event::Key {
        key: Key::Delete,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    whole(&mut rig, vec![key]);
    assert!(rig.notes(0).is_empty());
    assert_eq!(rig.steps(), 2);
}
#[test]
fn the_window_menu_opens_beside_its_button() {
    let mut rig = Rig::new(&[note(60, 0, 960)]);
    let words = |out: egui::FullOutput| {
        let text = out.shapes.into_iter().filter_map(|s| match s.shape {
            egui::Shape::Text(t) => Some((t.galley.text().to_owned(), t.pos)),
            _ => None,
        });
        text.collect::<Vec<_>>()
    };
    rig.click(pos2(1130. - 12., 18.));
    let shown = words(rig.frame(vec![]));
    let find = |shown: &[(String, Pos2)], name: &str| {
        let found = shown.iter().find(|w| w.0 == name);
        found.map(|w| w.1 + vec2(4., 6.))
    };
    let place = find(&shown, "Selection Display").expect("the menu is open");
    rig.click(place);
    assert!(rig.ed.selection);
    let place = find(&shown, "Track List").unwrap();
    rig.click(place);
    assert!(!rig.ed.list);
}
