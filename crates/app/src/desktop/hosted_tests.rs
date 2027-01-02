//! Takes while plug-ins in helper processes fail. This program is the helper.
use super::*;
use brotools_engine::plugins::{Foreign, Insert, State as Kept};
use brotools_hosting::{Helper, Hosting, LEVEL, Plugs, State};

const ASKED: &str = "BROTOOLS_TEST_HELPER";

/// Not a test of its own, but what the others start.
#[test]
fn helper() {
    if std::env::var_os(ASKED).is_some() {
        let gone = || {
            thread::sleep(Duration::from_secs(1));
            std::process::exit(0)
        };
        let run = || {
            let to = brotools_hosting::link::join()?;
            brotools_hosting::helper::run(to.try_clone()?, to, gone)
        };
        let done = run();
        std::process::exit(i32::from(done.is_err()));
    }
}
fn program() -> Result<Helper> {
    let mut helper = Helper::new(std::env::current_exe()?);
    let path = module_path!().split_once("::").ok_or("no path")?.1;
    helper.args = vec![
        format!("{path}::helper").into(),
        "--exact".into(),
        "--nocapture".into(),
        "--test-threads=1".into(),
    ];
    helper.env = vec![(ASKED.into(), "1".into())];
    Ok(helper)
}
fn open(id: &str) -> Result<Arc<Hosting>> {
    Ok(Hosting::open(program()?, id, RATE).map_err(|e| e.to_string())?)
}
/// Samples each take must reach, however slow the computer is.
const LONG: u64 = 30_000;
/// Only a take that stands still ever waits this long.
const LIMIT: Duration = Duration::from_secs(60);
#[test]
fn a_take_goes_on_whatever_a_plug_in_does() -> Result<()> {
    let mut cases = vec![
        ("test/half", 600, false),
        ("test/crash/30", 1500, true),
        ("test/hang/30", 3500, true),
        // Long enough for a busy computer, and short of one that hangs.
        ("test/slow/30/1200", 1800, false),
    ];
    let mut spoilt = 0;
    while let Some((id, time, again)) = cases.pop() {
        let slow = id.starts_with("test/slow");
        let mut desk = Desk::new()?;
        // One plays, and the other is on a track that records.
        let all = [open(id)?, open(id)?];
        let doc = desk.studio.doc.as_mut().unwrap();
        doc.minimum_frames = Some(60 * u64::from(RATE));
        doc.tracks[0].inserts = vec![all[0].insert()];
        doc.tracks[2].inserts = vec![all[1].insert()];
        desk.studio.ears.stale();
        desk.arm(&[1, 2, 3]);
        desk.studio.cursor = 5000;
        desk.record()?;
        let since = Instant::now();
        let mut heard = 0;
        // What became of the one that plays, without repetitions.
        let mut states = vec![];
        // How much a turn takes depends on the computer, so each case waits for
        // what it needs. A crash is only seen once the system has let go of the
        // process, which can write a dump of it first.
        let ready = |desk: &Desk, heard: usize| {
            let Some(live) = &desk.studio.tape.live else {
                return true;
            };
            let playing = all[0].statuses();
            let done = playing.last().is_some_and(|p| {
                (id == "test/half" || p.missed() > 0) && (!again || p.restarts() > 0)
            });
            live.at >= 5000 + LONG && heard > 10 && done
        };
        while since.elapsed() < Duration::from_millis(time)
            || (!ready(&desk, heard) && since.elapsed() < LIMIT)
        {
            // The callbacks alone, as if the window hung as well.
            for _ in 0..4 {
                heard += usize::from(desk.turn() > 0.);
            }
            desk.poll();
            // This one is late only once. Without a pause until then, its answer
            // cannot come in time on a slow computer either.
            let all = all[0].statuses();
            let none = all.last().is_none_or(|p| p.missed() == 0);
            states.extend(all.last().map(|p| p.state()));
            states.dedup();
            let live = desk.studio.tape.live.as_ref();
            if !(slow && none) {
                thread::sleep(Duration::from_millis(4));
            } else if live.is_none_or(|l| l.at >= 5000 + LONG) {
                // That block is long past.
                break;
            }
        }
        let live = desk.studio.tape.live.as_ref();
        let at = live
            .ok_or_else(|| format!("{id} {}", desk.studio.status))?
            .at;
        assert!(at >= 5000 + LONG, "{id} stands still at {at}");
        assert!(heard > 10, "{id}");
        let playing = all[0].statuses();
        let playing = playing.last().ok_or("nobody plays it")?;
        // The computer can stand still until the answer is there after all, or for so
        // long that it counts as a hang. Then another take is made behind this one.
        let hung = states.iter().filter(|s| **s == State::Hung).count();
        let known = states
            .iter()
            .all(|s| [State::Running, State::Hung].contains(s));
        let spoils = slow
            && spoilt < 10
            && known
            && playing.restarts() as usize == hung
            && (hung > 0 || playing.missed() == 0);
        if spoils {
            spoilt += 1;
            cases.push((id, time, again));
        } else {
            if id != "test/half" {
                assert!(playing.missed() > 0 && playing.told().is_some(), "{id}");
            }
            assert_eq!(playing.restarts() > 0, again, "{id} {playing:?}");
        }
        let given = desk.rig.now as u64;
        desk.studio.run(Action::Stop)?;
        desk.land();
        assert_eq!(desk.studio.status, "Recorded 3 tracks", "{id}");
        // Not one sample is missing or in another place.
        for (i, channels) in [(2, vec![3]), (3, vec![2, 3])] {
            let clip = desk.clips(i)[0].clone();
            assert_eq!(clip.start, 5000, "{id} {i}");
            // All that the inputs gave before the stop is there.
            let end = clip.offset + clip.frames;
            assert!(end >= given, "{id} {i} ends at {end} of {given}");
            assert!(clip.frames >= LONG, "{id} {i} has {} frames", clip.frames);
            let wanted = (0..clip.frames).flat_map(|n| {
                let at = (clip.offset + n) as usize;
                channels.iter().map(move |c| signal(*c, at))
            });
            assert!(desk.audio(&clip).into_iter().eq(wanted), "{id} {i}");
        }
    }
    Ok(())
}

fn echo(id: &str) -> Insert {
    Insert {
        foreign: Some(Foreign {
            format: "test".into(),
            id: id.into(),
            name: "Echo".into(),
            ..Foreign::default()
        }),
        ..Insert::default()
    }
}
impl Desk {
    /// With these plug-ins on the backing track and those that follow.
    fn hosting(ids: &[&str]) -> Result<(Self, Plugs)> {
        let mut desk = Self::new()?;
        let plugs = Plugs::for_tests(program()?);
        desk.studio.hosts.for_tests(plugs.clone());
        for (track, id) in ids.iter().enumerate() {
            let wire = mix::Wire::Found(track, Box::new(echo(id)));
            desk.studio.rewire(wire)?;
        }
        Ok((desk, plugs))
    }
    /// The same in a session that does not end while anything is waited for. The
    /// simulated interface can be far ahead of a plug-in that is started again.
    fn hosting_long(ids: &[&str]) -> Result<(Self, Plugs)> {
        let (mut desk, plugs) = Self::hosting(ids)?;
        let doc = desk.studio.doc.as_mut().unwrap();
        // A turn of 256 frames takes 5 ms at least.
        doc.minimum_frames = Some(LIMIT.as_secs() * 256 * 200 + LONG);
        let (doc, path) = (doc.clone(), desk.studio.path.clone());
        let pool = desk.studio.pool.clone();
        desk.studio.refresh(doc, path, pool)?;
        Ok((desk, plugs))
    }
    fn look(&mut self) {
        let studio = &mut self.studio;
        let _ = self
            .ctx
            .run(Default::default(), |ctx| studio.poll_hosts(ctx));
    }
    /// Plays, if anything does, until this holds.
    fn until(&mut self, what: &str, done: impl Fn(&Studio) -> bool) {
        let since = Instant::now();
        while !done(&self.studio) {
            assert!(since.elapsed() < LIMIT, "{what}: {}", self.studio.status);
            self.turn();
            self.poll();
            self.look();
            thread::sleep(Duration::from_millis(5));
        }
    }
    fn kept(&self, track: usize) -> &Foreign {
        let track = &self.studio.doc.as_ref().unwrap().tracks[track];
        track.inserts[0].foreign.as_ref().unwrap()
    }
    fn opened(&mut self, plugs: &Plugs, track: usize) -> Arc<Hosting> {
        let instance = self.kept(track).instance;
        self.until("opened", |_| plugs.hosting(instance).is_some());
        self.look();
        plugs.hosting(instance).unwrap()
    }
    /// Plays until `test/learn/40` has had its blocks. Those that came too late on a
    /// busy computer do not count.
    fn learns(&mut self, hosting: &Hosting) {
        self.until("has learnt", |s| {
            let missed = hosting.statuses().last().map_or(0, |p| p.missed());
            s.cursor > (42 + missed) * 128
        });
    }
}
fn level(x: f64) -> Option<Kept> {
    Some(Kept(x.to_le_bytes().into()))
}

#[test]
fn a_plug_in_that_opens_late_joins_what_plays() -> Result<()> {
    let (mut desk, plugs) = Desk::hosting(&["test/half"])?;
    // It is not open yet, and nobody waits for it.
    desk.studio.run(Action::Play)?;
    let hosting = desk.opened(&plugs, 0);
    let at = desk.studio.cursor;
    desk.until("plays", |_| !hosting.statuses().is_empty());
    assert!(desk.studio.playback.is_some() && desk.studio.cursor >= at);
    desk.until("goes on", |s| s.cursor > at + 5_000);
    let own = desk.kept(0);
    assert_eq!(hosts::word(Some(&plugs), own, true), "Native");
    assert_eq!(hosts::word(None, own, true), "Missing");
    assert_eq!(hosting.statuses().last().unwrap().state(), State::Running);
    desk.studio.run(Action::Stop)?;
    // An edit prepares the session again, which starts no helper.
    let before = hosting.statuses().len();
    desk.studio.rewire(mix::Wire::Insert(1, "trim"))?;
    assert!(hosting.statuses().len() <= before);
    // Undo takes it away, and redo brings it back with all it had.
    let kept = desk.kept(0).clone();
    desk.studio.run(Action::Undo(false))?;
    desk.studio.run(Action::Undo(false))?;
    assert!(
        desk.studio.doc.as_ref().unwrap().tracks[0]
            .inserts
            .is_empty()
    );
    desk.look();
    assert!(plugs.hosting(kept.instance).is_none());
    assert_eq!(hosts::word(Some(&plugs), &kept, false), "Offline");
    desk.studio.run(Action::Undo(true))?;
    assert_eq!(desk.kept(0).instance, kept.instance);
    desk.opened(&plugs, 0);
    Ok(())
}
#[test]
fn a_take_goes_through_the_plug_ins_of_the_session() -> Result<()> {
    let (mut desk, plugs) = Desk::hosting(&["test/half", "test/half", "test/half"])?;
    let all = [0, 2].map(|i| desk.opened(&plugs, i));
    desk.arm(&[2]);
    desk.studio.cursor = 5000;
    desk.record()?;
    desk.until("both play", |_| {
        all.iter().all(|h| !h.statuses().is_empty())
    });
    desk.step(60);
    desk.studio.run(Action::Stop)?;
    desk.land();
    assert_eq!(desk.studio.status, "Recorded 1 track");
    // The input is recorded as it came.
    let clip = desk.clips(2)[0].clone();
    let wanted = (0..clip.frames).map(|n| signal(3, (clip.offset + n) as usize));
    assert!(desk.audio(&clip).into_iter().eq(wanted));
    Ok(())
}
#[test]
fn a_save_has_the_state_of_what_plays() -> Result<()> {
    let (mut desk, plugs) = Desk::hosting(&["test/learn/1000000"])?;
    let hosting = desk.opened(&plugs, 0);
    assert_eq!(desk.kept(0).state, level(0.5));
    desk.studio.run(Action::Play)?;
    desk.until("plays", |s| s.cursor > 5_000);
    let mut insert = desk.studio.doc.as_ref().unwrap().tracks[0].inserts[0].clone();
    let own = insert.foreign.as_mut().unwrap();
    own.values.insert(LEVEL, 0.75);
    desk.studio.edit_insert(0, 0, insert);
    assert_eq!(hosting.values(), [(LEVEL, 0.75)]);
    desk.until("goes on", |s| s.cursor > 10_000);
    let since = Instant::now();
    desk.studio.run(Action::Save(false))?;
    assert!(since.elapsed() < Duration::from_millis(500));
    assert!(desk.studio.dirty(), "{}", desk.studio.status);
    desk.until("saved", |s| !s.dirty());
    assert!(desk.studio.status.starts_with("Saved · "));
    let saved = Session::load(&desk.studio.path)?;
    let kept = saved.tracks[0].inserts[0].foreign.as_ref().unwrap();
    assert_eq!(kept.state, level(0.75));
    // Opened again, it has all of it, and nothing has changed.
    desk.studio.run(Action::Stop)?;
    let path = desk.studio.path.clone();
    desk.studio.run(Action::Open(path))?;
    desk.opened(&plugs, 0);
    assert!(!desk.studio.dirty());
    assert_eq!(desk.kept(0).state, level(0.75));
    Ok(())
}
#[test]
fn a_save_goes_on_without_one_that_is_off() -> Result<()> {
    let (mut desk, plugs) = Desk::hosting_long(&["test/crash/3"])?;
    let hosting = desk.opened(&plugs, 0);
    desk.studio.run(Action::Play)?;
    // It crashes again and again, until it stays off.
    desk.until("is off", |_| {
        hosting
            .statuses()
            .last()
            .is_some_and(|s| s.state() == State::Off)
    });
    desk.look();
    let mut append = desk.studio.doc.clone().unwrap();
    append.tracks[0].inserts.push(Insert::new("trim"));
    assert!(desk.studio.hosted_edit(&append).is_none());
    assert!(
        desk.studio
            .hosts
            .words()
            .any(|w| w.contains("Echo on Backing"))
    );
    desk.studio.run(Action::Save(false))?;
    let since = Instant::now();
    desk.until("saved", |s| !s.dirty());
    assert!(since.elapsed() < Duration::from_secs(10));
    let told = &desk.studio.status;
    assert!(told.contains("Echo on Backing did not answer"), "{told}");
    assert!(told.contains("last known state"), "{told}");
    Ok(())
}
fn check_slider_shortcuts(ctx: &egui::Context, insert: &mut Insert, plugs: &Plugs, id: u32) {
    let original = insert.clone();
    let mut actions = Vec::new();
    for enable in [false, true] {
        for y in 0..40 {
            let pos = pos2(30., 20. + 5. * y as f32);
            let keys = egui::Modifiers::COMMAND | egui::Modifiers::MAC_CMD | start::START;
            let button = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: if enable {
                    keys | egui::Modifiers::ALT
                } else {
                    keys
                },
            };
            for events in [
                vec![egui::Event::PointerMoved(pos)],
                vec![button(true)],
                vec![button(false)],
            ] {
                let input = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(453., 260.))),
                    events,
                    ..Default::default()
                };
                let _ = ctx.run(input, |ctx| {
                    egui::CentralPanel::default()
                        .frame(egui::Frame::NONE)
                        .show(ctx, |ui| {
                            actions.extend(hosts::slider_controls(ui, insert, Some(plugs), true));
                        });
                });
                assert_eq!(*insert, original);
            }
            if actions.contains(&(id, enable)) {
                break;
            }
        }
        assert!(actions.contains(&(id, enable)));
    }
}

/// Opt in only with a trusted plug-in folder and locally built helper.
#[test]
#[ignore = "requires BROTOOLS_TEST_HELPER_PATH, BROTOOLS_TEST_PLUGIN_FOLDER and BROTOOLS_TEST_PLUGIN_ID"]
fn external_instrument_slider_shortcuts() -> Result<()> {
    use brotools_hosting::scan::{Scan, Which};
    let helper =
        Helper::new(std::env::var_os("BROTOOLS_TEST_HELPER_PATH").ok_or("missing helper")?);
    let folder = std::path::PathBuf::from(
        std::env::var_os("BROTOOLS_TEST_PLUGIN_FOLDER").ok_or("missing plug-in folder")?,
    );
    let id = std::env::var("BROTOOLS_TEST_PLUGIN_ID")?;
    if !folder.is_absolute() || !folder.is_dir() {
        return Err("choose an absolute plug-in folder".into());
    }
    let mut desk = Desk::new()?;
    let list = Scan {
        helper: &helper,
        folders: &[folder],
        store: &desk.dir.path().join("instruments.json"),
        limit: Duration::from_secs(20),
    }
    .run(Which::New, |_, _, _| true)
    .map_err(|e| e.to_string())?;
    let mut matches = list
        .found()
        .filter(|(f, _)| f.id == id && f.instrument && f.not.is_none());
    let (found, path) = matches.next().ok_or("usable instrument not found")?;
    let format = brotools_hosting::clap::format(path);
    if matches.next().is_some() || !matches!(format, "clap" | "lv2" | "vst3") {
        return Err("choose one unambiguous CLAP, VST3 or LV2 instrument".into());
    }
    drop(matches);
    let mut insert = echo(&id);
    let foreign = insert.foreign.as_mut().unwrap();
    foreign.instrument = true;
    foreign.name = found.name.clone();
    foreign.format = format.to_owned();
    let plugs = Plugs::new(helper, list);
    desk.studio.hosts.for_tests(plugs.clone());
    desk.studio.rewire(mix::Wire::Found(0, Box::new(insert)))?;
    let hosting = desk.opened(&plugs, 0);
    let knobs = hosting.knobs();
    let knob = knobs
        .iter()
        .find(|k| riding::plugs::offers(k))
        .ok_or("no automatable control")?;
    let mut shown = desk.studio.doc.as_ref().unwrap().tracks[0].inserts[0].clone();
    let before = hosting.value(knob);
    check_slider_shortcuts(&egui::Context::default(), &mut shown, &plugs, knob.id);
    assert_eq!(hosting.value(knob), before);
    Ok(())
}
#[test]
fn a_control_moves_with_its_group_and_undo_moves_it_back() -> Result<()> {
    let (mut desk, plugs) = Desk::hosting(&["test/half"])?;
    let hosting = desk.opened(&plugs, 0);
    let press = egui::Event::PointerButton {
        pos: pos2(60., 116.),
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: Default::default(),
    };
    // The sliders are drawn, and a click on one is an edit of the insert.
    let mut insert = desk.studio.doc.as_ref().unwrap().tracks[0].inserts[0].clone();
    let ctx = egui::Context::default();
    let mut seen = String::new();
    check_slider_shortcuts(&ctx, &mut insert, &plugs, LEVEL);
    for y in 0..40 {
        let place = pos2(30., 20. + 5. * y as f32);
        let click = |pressed| match press.clone() {
            egui::Event::PointerButton {
                button, modifiers, ..
            } => egui::Event::PointerButton {
                pos: place,
                button,
                pressed,
                modifiers,
            },
            other => other,
        };
        for events in [
            vec![egui::Event::PointerMoved(place)],
            vec![click(true)],
            vec![click(false)],
        ] {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(453., 260.))),
                events,
                ..Default::default()
            };
            let out = ctx.run(input, |ctx| {
                let panel = egui::CentralPanel::default().frame(egui::Frame::NONE);
                panel.show(ctx, |ui| hosts::sliders(ui, &mut insert, Some(&plugs)));
            });
            for shape in out.shapes {
                if let egui::Shape::Text(text) = shape.shape {
                    seen += text.galley.text();
                }
            }
        }
    }
    assert!(seen.contains("Echo") && seen.contains("Level"), "{seen}");
    let moved = insert.foreign.as_ref().unwrap().values.get(LEVEL).unwrap();
    assert!(moved < 0.2, "{moved}");
    desk.studio.edit_insert(0, 0, insert);
    assert_eq!(hosting.values(), [(LEVEL, moved)]);
    desk.studio.commit_pending_mix();
    desk.studio.run(Action::Undo(false))?;
    assert_eq!(hosting.values(), [(LEVEL, 0.5)]);
    desk.studio.run(Action::Undo(true))?;
    assert_eq!(hosting.values(), [(LEVEL, moved)]);
    assert_eq!(desk.kept(0).values, [(LEVEL, moved)].into());
    Ok(())
}
#[test]
fn a_freeze_fails_with_the_plug_in_and_changes_nothing() -> Result<()> {
    for (id, works) in [("test/half", true), ("test/crash/5", false)] {
        let (mut desk, plugs) = Desk::hosting(&[id])?;
        desk.opened(&plugs, 0);
        let before = desk.studio.doc.clone();
        desk.studio.press_render(0, freeze::Press::Toggle);
        let since = Instant::now();
        while desk.studio.rendering() {
            assert!(since.elapsed() < LIMIT);
            let studio = &mut desk.studio;
            let _ = desk
                .ctx
                .run(Default::default(), |ctx| studio.freezer_window(ctx));
            thread::sleep(Duration::from_millis(5));
        }
        let told = &desk.studio.status;
        assert_eq!(told.contains("Echo on Backing crashed"), !works, "{told}");
        assert_eq!(desk.studio.doc == before, !works);
        let frozen = &desk.studio.doc.as_ref().unwrap().tracks[0].frozen;
        assert_eq!(frozen.is_some(), works);
    }
    Ok(())
}
#[test]
fn found_effects_are_offered_and_a_search_holds_nothing_up() -> Result<()> {
    let mut desk = Desk::new()?;
    let store = desk.dir.path().join("Plug-ins.json");
    let plug = |id: &str, instrument: bool| {
        format!(
            r#"{{"id":"{id}","name":"{id} name","vendor":"Maker","version":"1","instrument":{instrument}}}"#
        )
    };
    let entry = |file: &str, outcome: String| {
        format!(
            r#"{{"place":"{file}","file":"{file}","size":1,"sha256":"","here":true,"outcome":{outcome}}}"#
        )
    };
    let found = format!(
        r#"{{"found":[{},{}]}}"#,
        plug("effect", false),
        plug("synth", true)
    );
    let all = [
        entry("/a.clap", found),
        entry("/b.clap", r#""crashed""#.into()),
    ];
    let list = format!(
        r#"{{"version":2,"entries":[{}],"cut":false}}"#,
        all.join(",")
    );
    std::fs::write(&store, list)?;
    // The only folder is one of this test, and the helper is not there.
    let folder = desk.dir.path().join("CLAP");
    std::fs::create_dir(&folder)?;
    let nobody = Helper::new(desk.dir.path().join("nobody"));
    desk.studio.hosts.set(nobody, vec![folder], store);
    desk.look();
    let mut chosen = None;
    let mut seen = String::new();
    let mut at = None;
    for _ in 0..6 {
        let press = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        let mut rounds = vec![vec![]];
        if let Some(at) = at {
            rounds = vec![
                vec![egui::Event::PointerMoved(at)],
                vec![press(at, true)],
                vec![press(at, false)],
            ];
        }
        for events in rounds {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(600., 400.))),
                events,
                ..Default::default()
            };
            let out = desk.ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    chosen = hosts::menu(ui, true).or(chosen.take());
                });
            });
            for shape in &out.shapes {
                if let egui::Shape::Text(text) = &shape.shape {
                    let words = text.galley.text();
                    seen += words;
                    if words == "Maker" || words == "effect name" {
                        at = Some(text.pos + text.galley.size() / 2.);
                    }
                }
            }
        }
        if chosen.is_some() {
            break;
        }
    }
    assert!(
        !seen.contains("synth") && seen.contains("Try Failed Again (1)"),
        "{seen}"
    );
    let chosen = chosen.ok_or("nothing was chosen")?;
    assert_eq!(chosen.foreign.as_ref().unwrap().id, "effect");
    desk.studio.rewire(mix::Wire::Found(0, Box::new(chosen)))?;
    assert_ne!(desk.kept(0).instance, 0);
    // The search runs beside the window, and an empty folder has nothing.
    desk.studio
        .hosts
        .search(brotools_hosting::scan::Which::New)?;
    let since = Instant::now();
    desk.look();
    assert!(since.elapsed() < Duration::from_secs(1));
    Ok(())
}
#[test]
fn an_input_is_heard_through_a_plug_in_that_opens_late() -> Result<()> {
    let (mut desk, plugs) = Desk::hosting(&["test/half", "test/half", "test/half"])?;
    desk.studio.arm(2, arm::Press::Record(arm::Reach::One));
    let hear = |desk: &mut Desk| {
        let studio = &mut desk.studio;
        let _ = desk.ctx.run(Default::default(), |ctx| {
            studio.poll_hosts(ctx);
            studio.poll_playback(ctx);
        });
    };
    hear(&mut desk);
    let hosting = desk.opened(&plugs, 2);
    let since = Instant::now();
    while hosting.statuses().is_empty() {
        assert!(since.elapsed() < LIMIT, "{}", desk.studio.status);
        hear(&mut desk);
        desk.turn();
        thread::sleep(Duration::from_millis(5));
    }
    Ok(())
}
#[test]
fn hosted_peer_monitor_owns_a_distinct_live_client() -> Result<()> {
    let (mut desk, plugs) = Desk::hosting_long(&["test/half", "test/half"])?;
    let edited = desk.opened(&plugs, 0);
    let peer = desk.opened(&plugs, 1);
    desk.studio.arm(1, arm::Press::Input(arm::Reach::One));
    desk.until("monitor runs", |s| {
        s.ears.hears(1) && peer.statuses().iter().any(|c| c.is_processing())
    });
    let monitor = peer.statuses()[0].clone();
    desk.studio.run(Action::Play)?;
    desk.until("backing runs", |s| {
        s.cursor > 8192 && edited.statuses().iter().any(|c| c.is_processing())
    });
    let clients = peer.statuses();
    eprintln!(
        "Hosted peer with input monitoring has {} clients during playback",
        clients.len()
    );
    assert!(clients.iter().any(|c| Arc::ptr_eq(c, &monitor)));
    assert!(clients.iter().any(|c| !Arc::ptr_eq(c, &monitor)));
    assert!(desk.studio.ears.open(1));
    let mut append = desk.studio.doc.clone().unwrap();
    append.tracks[0].inserts.push(Insert::new("trim"));
    assert!(desk.studio.hosted_edit(&append).is_none());
    Ok(())
}
#[test]
fn a_pause_does_not_keep_a_plug_in_out() -> Result<()> {
    let (mut desk, plugs) = Desk::hosting(&["test/half"])?;
    desk.studio.run(Action::Play)?;
    for _ in 0..4 {
        desk.turn();
    }
    desk.studio.run(Action::Pause)?;
    let hosting = desk.opened(&plugs, 0);
    desk.look();
    assert!(desk.studio.paused);
    desk.studio.run(Action::Play)?;
    desk.until("plays", |_| !hosting.statuses().is_empty());
    let at = desk.studio.cursor;
    desk.until("goes on", |s| s.cursor > at + 5_000);
    // One that waits is as good as before if nothing has changed.
    desk.studio.run(Action::Pause)?;
    desk.look();
    let before = hosting.statuses().len();
    desk.studio.run(Action::Play)?;
    assert_eq!(hosting.statuses().len(), before);
    Ok(())
}
#[test]
fn another_file_with_the_same_numbers_keeps_its_own_state() -> Result<()> {
    let (mut desk, plugs) = Desk::hosting(&["test/learn/1000000"])?;
    let hosting = desk.opened(&plugs, 0);
    desk.studio.run(Action::Save(false))?;
    desk.until("saved", |s| !s.dirty());
    let path = desk.studio.path.clone();
    let copy = path.with_file_name("Copy.brotools");
    std::fs::copy(&path, &copy)?;
    // This one goes on, and the other does not hear of it.
    desk.studio.run(Action::Play)?;
    let mut insert = desk.studio.doc.as_ref().unwrap().tracks[0].inserts[0].clone();
    insert.foreign.as_mut().unwrap().values.insert(LEVEL, 0.75);
    desk.studio.edit_insert(0, 0, insert);
    desk.until("plays", |s| s.cursor > 10_000);
    desk.studio.run(Action::Save(false))?;
    desk.until("saved", |s| !s.dirty());
    assert_eq!(desk.kept(0).state, level(0.75));
    desk.studio.run(Action::Open(copy.clone()))?;
    assert_eq!(desk.kept(0).state, level(0.5));
    assert!(desk.kept(0).values.is_empty() && !desk.studio.dirty());
    let plugs = desk.studio.hosts.plugs().unwrap().clone();
    let other = desk.opened(&plugs, 0);
    assert!(!Arc::ptr_eq(&hosting, &other));
    assert_eq!(desk.kept(0).state, level(0.5));
    // One that cannot be opened leaves the plug-ins of this one alone.
    std::fs::write(&path, "nothing")?;
    assert!(desk.studio.run(Action::Open(path)).is_err());
    assert!(plugs.hosting(desk.kept(0).instance).is_some());
    Ok(())
}
#[test]
fn a_session_without_numbers_is_saved_in_its_place() -> Result<()> {
    let mut desk = Desk::new()?;
    let path = desk.studio.path.clone();
    let mut doc = Session::load(&path)?;
    doc.tracks[0].inserts = vec![echo("test/half"), echo("test/half")];
    std::fs::write(&path, serde_json::to_vec(&doc)?)?;
    desk.studio.hosts.for_tests(Plugs::for_tests(program()?));
    desk.studio.run(Action::Open(path.clone()))?;
    assert_ne!(desk.kept(0).instance, 0);
    assert!(!desk.studio.dirty());
    desk.studio.run(Action::Save(false))?;
    assert!(desk.studio.status.starts_with("Saved · "));
    assert_eq!(Session::load(&path)?, *desk.studio.doc.as_ref().unwrap());
    // From here on another writer is still noticed.
    std::fs::write(&path, serde_json::to_vec(&doc)?)?;
    let told = desk.studio.run(Action::Save(false)).unwrap_err();
    assert!(told.to_string().contains("changed on disk"));
    Ok(())
}
#[test]
fn undo_goes_back_to_where_a_control_really_stood() -> Result<()> {
    let (mut desk, plugs) = Desk::hosting(&["test/learn/1000000"])?;
    let track = |desk: &mut Desk, change: fn(&mut Foreign)| -> Result<()> {
        let mut doc = desk.studio.doc.clone().unwrap();
        change(doc.tracks[0].inserts[0].foreign.as_mut().unwrap());
        let (path, pool) = (desk.studio.path.clone(), desk.studio.pool.clone());
        desk.studio.refresh(doc, path, pool)
    };
    desk.opened(&plugs, 0);
    // Its state says a quarter, and no control was ever set.
    track(&mut desk, |k| {
        k.instance = 77;
        k.state = Some(Kept(0.25f64.to_le_bytes().into()));
    })?;
    let first = desk.opened(&plugs, 0);
    assert!(desk.kept(0).values.is_empty());
    let mut insert = desk.studio.doc.as_ref().unwrap().tracks[0].inserts[0].clone();
    insert.foreign.as_mut().unwrap().values.insert(LEVEL, 0.75);
    desk.studio.edit_insert(0, 0, insert);
    desk.studio.commit_pending_mix();
    // It says a state with that in it, and is opened again from there.
    desk.studio.run(Action::Play)?;
    desk.until("plays", |s| s.cursor > 5_000);
    assert!(first.fetch(LIMIT).is_ok());
    desk.look();
    assert_eq!(desk.kept(0).state, level(0.75));
    desk.studio.run(Action::Stop)?;
    plugs.retry();
    desk.studio.run(Action::Undo(false))?;
    assert_eq!(desk.kept(0).values, [(LEVEL, 0.25)].into());
    assert_eq!(first.values(), [(LEVEL, 0.25)]);
    desk.studio.run(Action::Undo(true))?;
    assert_eq!(first.values(), [(LEVEL, 0.75)]);
    Ok(())
}
#[test]
fn a_render_with_old_settings_has_to_be_wanted() -> Result<()> {
    let (mut desk, plugs) = Desk::hosting_long(&["test/crash/3"])?;
    let hosting = desk.opened(&plugs, 0);
    desk.studio.run(Action::Play)?;
    desk.until("is off", |_| {
        hosting
            .statuses()
            .last()
            .is_some_and(|s| s.state() == State::Off)
    });
    let render = |desk: &mut Desk| {
        desk.studio.press_render(0, freeze::Press::Toggle);
        let since = Instant::now();
        while desk.studio.rendering() {
            assert!(since.elapsed() < LIMIT);
            let studio = &mut desk.studio;
            let _ = desk
                .ctx
                .run(Default::default(), |ctx| studio.freezer_window(ctx));
            thread::sleep(Duration::from_millis(5));
        }
        desk.studio.status.clone()
    };
    let told = render(&mut desk);
    assert!(told.contains("Echo on Backing did not answer"), "{told}");
    assert!(told.contains("once more"), "{told}");
    // Then it is tried, and this one crashes in there as well.
    let told = render(&mut desk);
    assert!(told.contains("Echo on Backing crashed"), "{told}");
    Ok(())
}
#[test]
fn a_save_behind_the_end_of_playback_and_edits_has_all_of_it() -> Result<()> {
    let (mut desk, plugs) = Desk::hosting_long(&["test/learn/40"])?;
    let hosting = desk.opened(&plugs, 0);
    desk.studio.run(Action::Play)?;
    desk.learns(&hosting);
    desk.studio.run(Action::Stop)?;
    desk.studio.run(Action::Save(false))?;
    // It waits, takes no other session in its place, and goes on being edited.
    if desk.studio.hosts.is_asking() {
        let other = desk.studio.path.with_file_name("Other.brotools");
        std::fs::copy(&desk.studio.path, &other)?;
        assert!(desk.studio.run(Action::Open(other)).is_err());
        desk.studio.doc.as_mut().unwrap().tracks[1].name = "Edited".into();
    }
    desk.until("saved", |s| !s.hosts.is_asking());
    // It has the session as it was when it was asked for. The edit came later, so it is
    // not saved, and nobody says that it is.
    assert!(desk.studio.status.starts_with("Saved · "));
    let saved = Session::load(&desk.studio.path)?;
    assert_eq!(saved.tracks[1].name, "Kick");
    let open = desk.studio.doc.clone().unwrap();
    assert_eq!(open.tracks[1].name, "Edited");
    assert!(desk.studio.dirty());
    desk.studio.run(Action::Save(false))?;
    desk.until("saved again", |s| !s.dirty() && !s.hosts.is_asking());
    assert_eq!(Session::load(&desk.studio.path)?, open);
    let kept = saved.tracks[0].inserts[0].foreign.as_ref().unwrap();
    assert_eq!(kept.state, level(0.25));
    Ok(())
}
#[test]
fn copies_that_are_written_elsewhere_have_the_state_as_well() -> Result<()> {
    let (mut desk, plugs) = Desk::hosting_long(&["test/learn/40"])?;
    let hosting = desk.opened(&plugs, 0);
    desk.studio.run(Action::Play)?;
    let mut doc = desk.studio.doc.clone().unwrap();
    desk.learns(&hosting);
    let capture = desk.studio.hosts.capture(&doc);
    capture.note(&mut doc, "Collected");
    let kept = doc.tracks[0].inserts[0].foreign.as_ref().unwrap();
    assert_eq!(kept.state, level(0.25));
    capture.insist(&mut doc, None)
}
#[test]
fn a_track_can_rest_with_its_plug_in() -> Result<()> {
    let (mut desk, plugs) = Desk::hosting(&["test/half"])?;
    desk.opened(&plugs, 0);
    let mut doc = desk.studio.doc.clone().unwrap();
    doc.set_active(&[0].into(), false)?;
    let (path, pool) = (desk.studio.path.clone(), desk.studio.pool.clone());
    desk.studio.refresh(doc, path, pool)?;
    desk.look();
    desk.studio.run(Action::Save(false))?;
    desk.until("saved", |s| !s.dirty());
    Ok(())
}

/// Two saves in a row, each with an edit in between, and one to another place.
#[test]
fn each_save_writes_what_it_was_asked_for() -> Result<()> {
    let (mut desk, plugs) = Desk::hosting(&["test/heavy/300"])?;
    desk.opened(&plugs, 0);
    let name = |s: &mut Studio, name: &str| {
        s.doc.as_mut().unwrap().tracks[1].name = name.into();
    };
    desk.studio.run(Action::Play)?;
    desk.until("plays", |s| s.cursor > 5_000);
    name(&mut desk.studio, "One");
    desk.studio.run(Action::Save(false))?;
    name(&mut desk.studio, "Two");
    desk.studio.run(Action::Save(false))?;
    // The same once more is one save.
    desk.studio.run(Action::Save(false))?;
    name(&mut desk.studio, "Three");
    let mut seen = vec![];
    let since = Instant::now();
    while desk.studio.hosts.is_asking() {
        assert!(since.elapsed() < LIMIT);
        desk.turn();
        desk.poll();
        desk.look();
        let now = Session::load(&desk.studio.path)?.tracks[1].name.clone();
        if seen.last() != Some(&now) {
            seen.push(now);
        }
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(seen[seen.len() - 2..], ["One", "Two"], "{seen:?}");
    assert!(desk.studio.dirty());
    assert_eq!(desk.studio.doc.as_ref().unwrap().tracks[1].name, "Three");
    // To another folder, what came later goes along and is still not saved.
    let folder = desk.dir.path().join("Elsewhere");
    std::fs::create_dir(&folder)?;
    let path = folder.join("Copy.brotools");
    let mut later = desk.studio.doc.clone();
    name(&mut desk.studio, "Four");
    desk.studio.save_elsewhere(path.clone(), &mut later)?;
    assert_eq!(Session::load(&path)?.tracks[1].name, "Four");
    let later = later.unwrap();
    assert_eq!(later.tracks[1].name, "Three");
    assert_eq!(
        later.tracks[0].clips[0].media,
        desk.studio.doc.as_ref().unwrap().tracks[0].clips[0].media
    );
    Ok(())
}
#[test]
fn a_take_tells_which_plug_ins_are_not_heard_in_it() -> Result<()> {
    let (mut desk, plugs) = Desk::hosting_long(&["test/half", "test/half", "test/half"])?;
    // Whatever opens from here on is not in a player with this.
    let before = plugs.stamp();
    desk.studio
        .rewire(mix::Wire::Found(0, Box::new(echo("test/half"))))?;
    desk.arm(&[2]);
    desk.studio.cursor = 5000;
    // Nobody waits for them. On a busy computer they can be open by then, so the take
    // counts as one from before.
    desk.record()?;
    desk.studio.playback.as_mut().unwrap().stamp.plugins = before;
    let told = |s: &Studio, what: &str| s.hosts.words().any(|w| w.contains(what));
    desk.until("opened", |s| {
        told(s, "Echo on Backing: The plug-in was not open")
    });
    assert!(desk.studio.tape.live.is_some());
    for _ in 0..20 {
        desk.turn();
        desk.poll();
        desk.look();
        // It stays on show.
        assert!(told(
            &desk.studio,
            "Echo on Backing: The plug-in was not open"
        ));
    }
    desk.studio.run(Action::Stop)?;
    desk.land();
    desk.look();
    assert!(!told(&desk.studio, "was not open"));
    // The next one plays them, and one of those fails. It comes only now, as it could
    // be open in time for the first take and fail there.
    desk.studio
        .rewire(mix::Wire::Found(0, Box::new(echo("test/crash/3"))))?;
    let track = &desk.studio.doc.as_ref().unwrap().tracks[0];
    let mut all = track.inserts.iter().filter_map(|i| i.foreign.as_ref());
    let failing = all.next_back().unwrap().instance;
    // hosting() may still expose the previous instance while a replacement opens.
    // A take uses only the generation that was open when recording started.
    desk.until("opened", |_| plugs.is_open(failing));
    let hosting = plugs.hosting(failing).unwrap();
    desk.record()?;
    desk.until("has failed", |s| {
        told(s, "Echo on Backing: The plug-in crashed")
    });
    desk.until("is off", |s| told(s, "Echo on Backing: The plug-in is off"));
    assert!(desk.studio.tape.live.is_some() && !hosting.statuses().is_empty());
    desk.studio.run(Action::Stop)?;
    desk.land();
    Ok(())
}
#[test]
fn new_effects_join_running_playback() -> Result<()> {
    use crate::desktop::plugins::Change;
    let (mut desk, plugs) = Desk::hosting_long(&[])?;
    desk.studio
        .arrange("Repeat backing while the helper loads", |doc| {
            let clips = &mut doc.tracks[0].clips;
            let first = clips[0].clone();
            for i in 1..=LIMIT.as_secs() {
                clips.push(brotools_engine::Clip {
                    start: i * first.frames,
                    ..first.clone()
                });
            }
            Ok(())
        })?;
    desk.studio.run(Action::Play)?;
    desk.until("transport moving", |s| s.cursor > 4096);
    for (track, slot) in [(0, None), (1, None), (0, Some(0))] {
        let prior = desk.studio.playback.as_ref().unwrap().ctrl.clone();
        let at = prior.reached();
        let edit = Change::Found(slot, Box::new(echo("test/half")));
        assert!(desk.studio.change_chain(track, edit)?);
        assert!(desk.studio.playback.is_some(), "{}", desk.studio.status);
        let host = desk.opened(&plugs, track);
        desk.until("new effect heard while moving", |s| {
            s.playback.as_ref().is_some_and(|p| {
                p.ctrl.reached() > at
                    && !Arc::ptr_eq(&prior, &p.ctrl)
                    && host
                        .statuses()
                        .last()
                        .is_some_and(|v| v.state() == State::Running)
            })
        });
        if (track, slot) == (0, None) {
            // Match a run of stereo samples at an unknown transport position.
            // A dry handoff, silence or double processing cannot pass.
            let since = Instant::now();
            loop {
                assert!(
                    since.elapsed() < LIMIT,
                    "no half-level backing in the new player"
                );
                let out = desk.rig.turn(
                    |out, time, now| {
                        desk.ends
                            .borrow_mut()
                            .0
                            .as_mut()
                            .unwrap()
                            .render(out, time, now);
                    },
                    |_, _, _| {},
                );
                assert!(out.len() >= 32 * 4);
                if desk.music.windows(32).any(|frames| {
                    frames
                        .iter()
                        .zip(out.as_chunks::<4>().0.iter())
                        .all(|(sample, y)| {
                            (sample[0] * 0.5 - y[0]).abs() < 1e-6
                                && (sample[1] * 0.5 - y[1]).abs() < 1e-6
                        })
                }) {
                    break;
                }
                desk.poll();
                desk.look();
                thread::sleep(Duration::from_millis(5));
            }
        }
        if track == 1 {
            let first = desk.opened(&plugs, 0);
            assert!(!Arc::ptr_eq(&first, &host));
        }
    }
    Ok(())
}
#[test]
fn appending_trim_to_one_running_host_keeps_the_exact_stereo_timeline() -> Result<()> {
    verify_hosted_edits(&[1], 0, false)
}
#[test]
fn appending_trim_to_several_running_hosts_keeps_the_exact_stereo_timeline() -> Result<()> {
    verify_hosted_edits(&[2], 0, false)?;
    verify_hosted_edits(&[3], 0, false)
}
#[test]
fn appending_trim_to_parallel_hosted_chains_keeps_both_timelines() -> Result<()> {
    verify_hosted_edits(&[1, 2], 0, false)?;
    verify_hosted_edits(&[1, 2], 1, false)?;
    verify_hosted_edits(&[1, 1], 1, false)
}
#[test]
fn final_native_effect_can_be_replaced_and_removed_with_hosted_chains_running() -> Result<()> {
    verify_hosted_edits(&[1], 0, true)?;
    verify_hosted_edits(&[1, 2], 0, true)?;
    verify_hosted_edits(&[1, 2], 1, true)
}
fn verify_suffix_refusals(studio: &mut Studio, target: usize, count: usize) {
    let current = studio.doc.as_ref().unwrap().clone();
    let mut remove = current.clone();
    remove.tracks[target].inserts.pop();
    assert!(studio.hosted_edit(&remove).is_some());
    let mut replacement = current.clone();
    replacement.tracks[target].inserts[count] = Insert::new("limiter");
    assert!(studio.hosted_edit(&replacement).is_none());
    let mut doubled = current.clone();
    doubled.tracks[target].inserts.push(Insert::new("trim"));
    assert!(studio.hosted_edit(&doubled).is_none());
    let mut reordered = current.clone();
    reordered.tracks[target].inserts.swap(count, 0);
    assert!(studio.hosted_edit(&reordered).is_none());
    // Reject unsafe outgoing effects, even on a shorter path
    // where their latency could leave the graph delay unchanged.
    for fault in [
        "delay",
        "bypass",
        "key",
        "hardware",
        "automation",
        "saved state",
    ] {
        let mut altered = current.clone();
        let effect = &mut altered.tracks[target].inserts[count];
        match fault {
            "delay" => *effect = Insert::new("limiter"),
            "bypass" => effect.bypass = true,
            "key" => effect.key = Some("Input".into()),
            "hardware" => effect.hardware = Some("Loop".into()),
            "automation" => {
                effect.moves.insert("gain".into(), Default::default());
            }
            _ => effect.original_state = Some("ff".into()),
        }
        let original = studio.doc.replace(altered);
        assert!(studio.hosted_edit(&remove).is_none(), "{fault}");
        studio.doc = original;
    }
}
fn verify_hosted_edits(counts: &[usize], target: usize, replace_and_remove: bool) -> Result<()> {
    verify_hosted_pair(counts, target, replace_and_remove, Peer::Plain)
}
#[test]
fn hosted_peer_keeps_its_inverted_trim_during_edits() -> Result<()> {
    verify_hosted_pair(&[2, 1], 0, true, Peer::Static)?;
    verify_hosted_pair(&[2, 1], 1, true, Peer::Static)
}
#[test]
fn hosted_peer_keeps_static_balance_alone_or_with_trim_in_either_order() -> Result<()> {
    verify_hosted_pair(&[2, 1], 0, true, Peer::BalanceOnly)?;
    verify_hosted_pair(&[2, 1], 1, true, Peer::BalanceOnly)?;
    verify_hosted_pair(&[2, 1], 0, true, Peer::BalanceLast)?;
    verify_hosted_pair(&[1, 2], 1, true, Peer::BalanceFirst)?;
    verify_hosted_pair(&[1, 2], 1, false, Peer::BalanceSeek)?;
    verify_hosted_pair(&[2, 1], 1, true, Peer::BalanceLast)?;
    verify_hosted_pair(&[1, 2], 0, true, Peer::BalanceFirst)
}
#[test]
fn hosted_peer_keeps_balance_ramps_and_held_positions() -> Result<()> {
    verify_hosted_pair(&[2, 1], 0, true, Peer::Pan)?;
    verify_hosted_pair(&[2, 1], 1, true, Peer::Pan)?;
    verify_hosted_pair(&[1, 2], 0, false, Peer::PanLast)?;
    verify_hosted_pair(&[1, 2], 1, false, Peer::PanFirstSeek)
}
#[test]
fn moving_trim_follows_the_uninterrupted_gain_on_either_hosted_peer() -> Result<()> {
    verify_hosted_pair(&[2, 1], 0, true, Peer::Moving)?;
    verify_hosted_pair(&[1, 2], 1, true, Peer::Switches)?;
    verify_hosted_pair(&[2, 1], 0, false, Peer::Seeking)?;
    verify_hosted_pair(&[2, 1], 1, false, Peer::Seeking)?;
    verify_hosted_pair(&[2, 1], 1, true, Peer::Switches)?;
    verify_hosted_pair(&[2, 1], 1, true, Peer::Moving)
}
#[test]
fn moving_trim_follows_its_own_slot_beside_another_processor() -> Result<()> {
    verify_hosted_pair(&[2, 1], 0, true, Peer::FixedAfter("trim"))?;
    verify_hosted_pair(&[1, 2], 0, true, Peer::FixedBefore("trim"))?;
    verify_hosted_pair(&[2, 1], 0, true, Peer::TwoTrims)?;
    verify_hosted_pair(&[1, 2], 0, true, Peer::TwoTrims)?;
    verify_hosted_pair(&[1, 2], 1, false, Peer::TwoTrimsSeek)?;
    // A third, hosted-only path sets the full delay independently of
    // the edited track and the automated peer.
    verify_hosted_pair(&[1, 1, 2], 0, true, Peer::Switches)?;
    // Check a separate Position lane while both Trim clocks transfer.
    verify_hosted_pair(&[1, 1, 2], 0, true, Peer::TwoTrims)?;
    verify_hosted_pair(&[1, 1, 2], 1, false, Peer::TwoTrimsSeek)?;
    verify_hosted_pair(&[2, 1], 1, true, Peer::FixedAfter("balance"))?;
    verify_hosted_pair(&[1, 2], 1, false, Peer::FixedBeforeSeek("balance"))
}
#[test]
fn moving_trim_and_balance_share_one_compensated_peer_clock() -> Result<()> {
    verify_hosted_pair(&[2, 1], 0, true, Peer::PanAfterRide)?;
    verify_hosted_pair(&[1, 2], 0, true, Peer::PanBeforeRide)?;
    verify_hosted_pair(&[1, 2], 1, false, Peer::PanBeforeRideSeek)
}
#[derive(PartialEq)]
enum Peer {
    TwoTrims,
    TwoTrimsSeek,
    PanAfterRide,
    PanBeforeRide,
    PanBeforeRideSeek,
    FixedBefore(&'static str),
    FixedAfter(&'static str),
    FixedBeforeSeek(&'static str),
    Plain,
    Static,
    BalanceOnly,
    BalanceFirst,
    BalanceLast,
    BalanceSeek,
    Pan,
    PanLast,
    PanFirstSeek,
    Moving,
    Switches,
    Seeking,
}
fn verify_hosted_pair(
    counts: &[usize],
    target: usize,
    replace_and_remove: bool,
    peer: Peer,
) -> Result<()> {
    let paired = matches!(peer, Peer::TwoTrims | Peer::TwoTrimsSeek);
    let companion = match peer {
        Peer::FixedBefore(id) | Peer::FixedBeforeSeek(id) => Some((id, true)),
        Peer::FixedAfter(id) => Some((id, false)),
        _ => None,
    };
    let pan_before_ride = matches!(peer, Peer::PanBeforeRide | Peer::PanBeforeRideSeek);
    let together = pan_before_ride || peer == Peer::PanAfterRide;
    let ridden_index = usize::from(pan_before_ride || matches!(companion, Some((_, true))));
    let panning = together || matches!(peer, Peer::Pan | Peer::PanLast | Peer::PanFirstSeek);
    let peer_trim = !matches!(peer, Peer::Plain | Peer::BalanceOnly | Peer::Pan);
    // Use exact stereo multipliers independent of either effect.
    let balance = match peer {
        Peer::BalanceFirst
        | Peer::BalanceSeek
        | Peer::PanFirstSeek
        | Peer::PanBeforeRide
        | Peer::PanBeforeRideSeek => Some((-0.625, [1., 0.375], true)),
        Peer::BalanceOnly | Peer::BalanceLast | Peer::Pan | Peer::PanLast | Peer::PanAfterRide => {
            Some((0.375, [0.625, 1.], false))
        }
        _ => None,
    };
    const SEEK: usize = 25_889;
    let seeking = matches!(
        peer,
        Peer::Seeking
            | Peer::TwoTrimsSeek
            | Peer::BalanceSeek
            | Peer::PanFirstSeek
            | Peer::FixedBeforeSeek(_)
            | Peer::PanBeforeRideSeek
    );
    let switches =
        paired || together || companion.is_some() || matches!(peer, Peer::Switches | Peer::Seeking);
    let moving = peer == Peer::Moving || switches;
    const SHIFT: usize = 317;
    let count = counts[target];
    use crate::desktop::plugins::Change;
    use std::sync::atomic::Ordering::Acquire;
    let (mut desk, plugs) = Desk::hosting_long(&[])?;
    desk.studio.rework("Repeat reference audio", |doc, _, _| {
        let clips = &mut doc.tracks[0].clips;
        let first = clips[0].clone();
        for n in 1..5 {
            clips.push(brotools_engine::Clip {
                start: n * first.frames,
                ..first.clone()
            });
        }
        if counts.len() == 3 {
            let mut third = doc.tracks[0].clone();
            third.name = "Longest".into();
            third.gain = 0.25;
            for clip in &mut third.clips {
                clip.start += 2 * SHIFT as u64;
            }
            doc.tracks[2] = third;
        }
        if counts.len() >= 2 {
            // A different start and level distinguish the two timelines.
            let mut other = brotools_engine::Track::auxiliary("Parallel".into());
            other.routing.auxiliary = false;
            other.clips = doc.tracks[0].clips.clone();
            other.gain = 0.5;
            for clip in &mut other.clips {
                clip.start += SHIFT as u64;
            }
            doc.tracks[1] = other;
        }
        Ok([target].into())
    })?;
    for (i, &slots) in counts.iter().enumerate() {
        for _ in 0..slots {
            desk.studio
                .rewire(mix::Wire::Found(i, Box::new(echo("test/half"))))?;
        }
    }
    if peer != Peer::Plain {
        // Polarity makes a reset or skipped Trim audible at the first frame.
        desk.studio.rework("Set parallel processors", |doc, _, _| {
            let peer = 1 - target;
            let mut trim = Insert::new("trim");
            trim.params.insert("invert".into(), 1.);
            if moving {
                // A gradual gain ride and a step every other device block.
                let gain = &brotools_engine::plugins::spec("trim").unwrap().params[0];
                let points = (0..1024)
                    .map(|n| brotools_engine::GainPoint {
                        frame: n * 256,
                        gain: gain.spot(if n % 2 == 0 { -18. } else { 0. }),
                        step: n % 2 != 0,
                    })
                    .collect::<Vec<_>>();
                trim.moves.insert("gain".into(), points.into());
                if switches {
                    // Between the old and the incoming 32-frame read ticks.
                    for (control, period) in [("invert", 64), ("mute", 96)] {
                        let points = (0..4096)
                            .map(|n| brotools_engine::GainPoint {
                                frame: n * period + 7,
                                gain: if n % 2 == 0 { 1. } else { 0. },
                                step: true,
                            })
                            .collect::<Vec<_>>();
                        trim.moves.insert(control.into(), points.into());
                    }
                }
            }
            let slots = &mut doc.tracks[peer].inserts;
            if peer_trim {
                slots.push(trim);
            }
            if paired {
                // A second smoothed lane on a different cadence exposes
                // copying only the tick and gain of the first insert.
                let mut second = Insert::new("trim");
                second.params.insert("gain".into(), -4.);
                let gain = &brotools_engine::plugins::spec("trim").unwrap().params[0];
                let points = (0..1024)
                    .map(|n| brotools_engine::GainPoint {
                        frame: n * 229 + 11,
                        gain: gain.spot(if n % 2 == 0 { -13. } else { 3. }),
                        step: n % 2 == 0,
                    })
                    .collect::<Vec<_>>();
                second.moves.insert("gain".into(), points.into());
                slots.push(second);
            }
            if let Some((id, first)) = companion {
                let mut fixed = Insert::new(id);
                let (key, setting) = if id == "trim" {
                    ("gain", -6.)
                } else {
                    ("position", -0.625)
                };
                fixed.params.insert(key.into(), setting);
                slots.insert(slots.len() - usize::from(first), fixed);
            }
            if let Some((position, _, first)) = balance {
                let mut pan = Insert::new("balance");
                pan.params.insert("position".into(), position);
                if panning {
                    // Alternating ramps and holds do not line up with either clock.
                    let points = (0..1024)
                        .map(|n| brotools_engine::GainPoint {
                            frame: n * 251,
                            gain: if n % 2 == 0 { 0.125 } else { 0.875 },
                            step: n % 2 == 1,
                        })
                        .collect::<Vec<_>>();
                    pan.moves.insert("position".into(), points.into());
                }
                slots.insert(slots.len() - usize::from(first), pan);
            }
            if paired && counts.len() == 3 {
                let mut pan = Insert::new("balance");
                let points = (0..1024)
                    .map(|n| brotools_engine::GainPoint {
                        frame: n * 197,
                        gain: if n % 2 == 0 { 0.25 } else { 0.875 },
                        step: n % 2 == 0,
                    })
                    .collect::<Vec<_>>();
                pan.moves.insert("position".into(), points.into());
                doc.tracks[2].inserts.push(pan);
                return Ok([peer, 2].into());
            }
            Ok([peer].into())
        })?;
    }
    let uninterrupted = if moving {
        // Half-level helpers have no other effect on the signal. Replace
        // them by their exact gains in a single continuous reference pass.
        let mut reference = desk.studio.doc.clone().unwrap();
        for (track, &slots) in reference.tracks.iter_mut().zip(counts) {
            track.inserts.drain(..slots);
            track.gain *= 0.5f32.powi(slots as i32);
        }
        if switches {
            // The drained prefix contains only half-level hosted clients.
            let tail = &reference.tracks[1 - target].inserts;
            assert_eq!(
                tail.len(),
                1 + usize::from(paired || companion.is_some() || together)
            );
            if paired {
                assert_ne!(tail[0].moves["gain"], tail[1].moves["gain"]);
            }
            if let Some((id, _)) = companion {
                let fixed = &tail[1 - ridden_index];
                assert_eq!(fixed.plugin, id);
                assert!(!fixed.params.is_empty() && fixed.moves.is_empty());
            }
            let ride = &tail[ridden_index];
            assert_eq!(ride.plugin, "trim");
            assert_eq!(ride.moves.len(), 3);
            for id in ["gain", "invert", "mute"] {
                assert!(!ride.moves[id].is_empty());
            }
        }
        if together {
            // Keep only the continuous Trim signal. Calculate Position and
            // the other track separately, without the engine's pan code.
            reference.tracks[target].gain = 0.;
            let tail = &mut reference.tracks[1 - target].inserts;
            let balance = tail.remove(1 - ridden_index);
            assert_eq!(balance.plugin, "balance");
            assert!(!balance.moves["position"].is_empty());
            assert_eq!(tail[0].plugin, "trim");
        }
        let mut player = reference.prepare(&desk.studio.path)?;
        let mut frames = vec![[0.; 2]; RATE as usize * 5];
        player.play();
        for part in frames.chunks_mut(256) {
            player.render(part);
        }
        if seeking {
            player.seek(SEEK as u64);
            player.play();
            for part in frames[SEEK..].chunks_mut(256) {
                player.render(part);
            }
        }
        Some(frames)
    } else {
        None
    };
    let ids = desk
        .studio
        .doc
        .as_ref()
        .unwrap()
        .tracks
        .iter()
        .flat_map(|t| &t.inserts)
        .filter_map(|i| i.foreign.as_ref().map(|f| f.instance))
        .collect::<Vec<_>>();
    desk.until("all effects open", |_| {
        ids.iter().all(|&id| plugs.is_open(id))
    });
    let hosts = ids
        .iter()
        .map(|&id| plugs.hosting(id).unwrap())
        .collect::<Vec<_>>();
    desk.studio.run(Action::Play)?;
    assert!(hosts.iter().all(|h| !h.statuses()[0].is_processing()));
    desk.until("processed backing", |s| s.cursor > 8192);
    if moving || panning {
        // Keep the replacement's start off the 32-frame automation grid.
        desk.rig.turn(
            |out, time, now| {
                desk.ends
                    .borrow_mut()
                    .0
                    .as_mut()
                    .unwrap()
                    .render(&mut out[..13 * 4], time, now)
            },
            |_, _, _| {},
        );
    }
    let mut append = desk.studio.doc.clone().unwrap();
    append.tracks[target].inserts.push(Insert::new("trim"));
    plugs.still(true);
    assert!(desk.studio.hosted_edit(&append).is_none());
    plugs.still(false);
    let shorter_ride = (moving || panning) && counts[1 - target] < count;
    assert!(desk.studio.hosted_edit(&append).is_some());
    if balance.is_some() {
        let other = 1 - target;
        let original = desk.studio.doc.clone().unwrap();
        for index in counts[other]..original.tracks[other].inserts.len() {
            let slot = &original.tracks[other].inserts[index];
            let lane = if slot.plugin == "trim" {
                "gain"
            } else {
                "position"
            };
            for fail in [
                "ride", "suspend", "bypass", "repeat", "stateful", "write", "stale",
            ] {
                let mut altered = original.clone();
                let t = &mut altered.tracks[other];
                let native = &mut t.inserts[index];
                match fail {
                    "ride" => {
                        native.moves.insert(
                            lane.into(),
                            vec![brotools_engine::GainPoint {
                                frame: 0,
                                gain: 0.5,
                                step: true,
                            }]
                            .into(),
                        );
                    }
                    "suspend" => {
                        native.suspended.insert(lane.into());
                    }
                    "bypass" => native.bypass = true,
                    "repeat" if !peer_trim => t.inserts.push(Insert::new("balance")),
                    "repeat" => {
                        *native = Insert::new(if slot.plugin == "trim" {
                            "balance"
                        } else {
                            "trim"
                        })
                    }
                    "stateful" => *native = Insert::new("verb"),
                    "stale" if together && slot.plugin == "trim" => {
                        native.params.insert("range".into(), 1.);
                    }
                    "stale" => native.params.clear(),
                    _ => t.props.automation.mode = brotools_engine::AutomationMode::Write,
                }
                desk.studio.doc = Some(altered.clone());
                altered.tracks[target].inserts.push(Insert::new("trim"));
                assert!(
                    desk.studio.hosted_edit(&altered).is_none(),
                    "{index} {fail}"
                );
            }
            desk.studio.doc = Some(original.clone());
        }
        assert!(desk.studio.hosted_edit(&append).is_some());
    }
    if together || paired {
        // Equal values in a new allocation are not the prepared lane.
        let other = 1 - target;
        for index in counts[other]..counts[other] + 2 {
            let mut replaced = append.clone();
            let line = replaced.tracks[other].inserts[index]
                .moves
                .values_mut()
                .next()
                .unwrap();
            *line = line.to_vec().into();
            assert_eq!(replaced, append);
            assert!(desk.studio.hosted_edit(&replaced).is_none());
        }
    }
    if let Some((id, _)) = companion {
        let other = 1 - target;
        let fixed = counts[other] + 1 - ridden_index;
        let original = desk.studio.doc.clone().unwrap();
        for fault in ["bypass", "two lanes", "stale", "reordered"] {
            let mut altered = original.clone();
            let slots = &mut altered.tracks[other].inserts;
            match fault {
                "bypass" => slots[fixed].bypass = true,
                "two lanes" => {
                    let points = slots[counts[other] + ridden_index].moves["gain"].clone();
                    let key = if id == "trim" { "gain" } else { "position" };
                    slots[fixed].moves.insert(key.into(), points);
                }
                "stale" => slots[fixed].params.clear(),
                _ => slots.swap(fixed, counts[other] + ridden_index),
            }
            desk.studio.doc = Some(altered.clone());
            altered.tracks[target].inserts.push(Insert::new("trim"));
            assert!(desk.studio.hosted_edit(&altered).is_none(), "{fault}");
        }
        desk.studio.doc = Some(original);
    }
    if moving || balance.is_some() {
        let original = desk.studio.doc.clone().unwrap();
        for fail in [
            "changed",
            "suspended",
            "range",
            "bypass",
            "off",
            "writing",
            "saturation",
        ] {
            let mut altered = original.clone();
            let track = &mut altered.tracks[1 - target];
            let trim = &mut track.inserts[counts[1 - target] + ridden_index];
            if !moving && matches!(fail, "changed" | "suspended" | "bypass" | "range") {
                continue;
            }
            match fail {
                "changed" => Arc::make_mut(trim.moves.get_mut("gain").unwrap())[0].gain = 0.,
                "suspended" => {
                    trim.suspended.insert("gain".into());
                }
                "bypass" | "range" => {
                    trim.moves.insert(fail.into(), trim.moves["gain"].clone());
                }
                "off" => track.props.automation.mode = brotools_engine::AutomationMode::Off,
                "writing" => track.props.automation.mode = brotools_engine::AutomationMode::Touch,
                _ => altered.grouping.saturation.enabled = true,
            }
            desk.studio.doc = Some(altered.clone());
            altered.tracks[target].inserts.push(Insert::new("trim"));
            assert!(desk.studio.hosted_edit(&altered).is_none(), "{fail}");
        }
        desk.studio.doc = Some(original);
        let delay = desk.studio.playback.as_ref().unwrap().linear_delay;
        for other in [None, delay.map(|d| d + 1)] {
            desk.studio.playback.as_mut().unwrap().linear_delay = other;
            assert!(desk.studio.hosted_edit(&append).is_none());
        }
        if counts[1 - target] < count {
            // The scalar slots sit before the final pad. Their local
            // delay alone can never certify the transport's full delay.
            let shorter =
                counts[1 - target] * brotools_hosting::LEAD * brotools_hosting::wire::BLOCK;
            desk.studio.playback.as_mut().unwrap().linear_delay = Some(shorter);
            assert!(desk.studio.hosted_edit(&append).is_none());
        }
        desk.studio.playback.as_mut().unwrap().linear_delay = delay;
    }
    if peer != Peer::Plain {
        let peer = 1 - target;
        let mut changed = append.clone();
        changed.tracks[peer]
            .inserts
            .last_mut()
            .unwrap()
            .params
            .clear();
        assert!(desk.studio.hosted_edit(&changed).is_none());
        // The retained suffix must remain unchanged after a hosted prefix.
        let original = desk.studio.doc.clone().unwrap();
        let slots = &original.tracks[peer].inserts;
        let prefix = &slots[..slots.len() - 1];
        let mut bypassed = slots.clone();
        bypassed.last_mut().unwrap().bypass = true;
        for inserts in [
            vec![Insert::new("trim")],
            [prefix, &[Insert::new("eq7")]].concat(),
            [prefix, &[Insert::new("limiter")]].concat(),
            [slots.as_slice(), &[Insert::new("trim")]].concat(),
            bypassed,
        ] {
            let mut next = append.clone();
            next.tracks[peer].inserts = inserts.clone();
            desk.studio.doc.as_mut().unwrap().tracks[peer].inserts = inserts;
            assert!(desk.studio.hosted_edit(&next).is_none());
        }
        desk.studio.doc = Some(original);
    }
    let mut delayed = append.clone();
    delayed.tracks[target].inserts[count] = Insert::new("limiter");
    assert!(desk.studio.hosted_edit(&delayed).is_none());
    if counts.len() == 3 {
        // Only one track can own the Trim transfer. Both session
        // views agree about the second ride, but it still needs a clock.
        let mut both = desk.studio.doc.clone().unwrap();
        let extra = both.tracks[1 - target].inserts[counts[1 - target]].clone();
        if paired {
            let mut replaced = append.clone();
            let line = replaced.tracks[2].inserts[counts[2]]
                .moves
                .get_mut("position")
                .unwrap();
            *line = line.to_vec().into();
            assert_eq!(replaced, append);
            assert!(desk.studio.hosted_edit(&replaced).is_none());
            both.tracks[2].inserts.pop();
        }
        both.tracks[2].inserts.push(extra);
        let original = desk.studio.doc.replace(both.clone());
        both.tracks[target].inserts.push(Insert::new("trim"));
        assert!(desk.studio.hosted_edit(&both).is_none());
        desk.studio.doc = original;
        for fault in ["route", "monitor", "another edit", "duplicate client"] {
            let mut altered = append.clone();
            let strip = &mut altered.tracks[2];
            match fault {
                "route" => strip.routing.output = Some("Bus".into()),
                "monitor" => strip.props.input_only.0 = true,
                "another edit" => strip.inserts.push(Insert::new("trim")),
                _ => strip.inserts[0] = append.tracks[target].inserts[0].clone(),
            }
            assert!(desk.studio.hosted_edit(&altered).is_none(), "{fault}");
        }
    }
    if counts.len() >= 2 {
        let other = 1 - target;
        let mut altered = append.clone();
        altered.tracks[other].inserts[0].bypass = true;
        assert!(desk.studio.hosted_edit(&altered).is_none());
        let mut altered = append.clone();
        altered.tracks[other].inserts.push(Insert::new("trim"));
        assert!(desk.studio.hosted_edit(&altered).is_none());
        let mut altered = append.clone();
        altered.tracks[other].routing.output = Some("Bus".into());
        assert!(desk.studio.hosted_edit(&altered).is_none());
        let mut altered = append.clone();
        altered.tracks[other].props.delay.offset = 1;
        assert!(desk.studio.hosted_edit(&altered).is_none());
        let mut altered = append.clone();
        altered.tracks[other].props.input_only.0 = true;
        assert!(desk.studio.hosted_edit(&altered).is_none());
        let mut altered = append.clone();
        altered.compensate(false);
        assert!(desk.studio.hosted_edit(&altered).is_none());
        let mut altered = append.clone();
        let unused = altered
            .tracks
            .iter_mut()
            .find(|strip| strip.inserts.is_empty())
            .expect("the recording fixture leaves an unused strip");
        unused.inserts.push(Insert::new("trim"));
        assert!(desk.studio.hosted_edit(&altered).is_none());
    }
    if count > 1 {
        let mut altered = append.clone();
        altered.tracks[target].inserts.swap(0, count - 1);
        assert!(desk.studio.hosted_edit(&altered).is_none());
        let mut altered = append.clone();
        altered.tracks[target].inserts[count - 1] = altered.tracks[target].inserts[0].clone();
        assert!(desk.studio.hosted_edit(&altered).is_none());
        let mut altered = append.clone();
        altered.tracks[target].inserts[count - 1].bypass = true;
        assert!(desk.studio.hosted_edit(&altered).is_none());
        let mut altered = append.clone();
        altered.tracks[target].inserts[count - 1]
            .foreign
            .as_mut()
            .unwrap()
            .state = level(0.125);
        assert!(desk.studio.hosted_edit(&altered).is_none());
    }
    append.tracks[target].inserts[count] = Insert::new("drums");
    assert!(desk.studio.hosted_edit(&append).is_none());
    let mut edits = vec![("append", Change::Add("trim"))];
    if replace_and_remove {
        edits.push(("replace", Change::Replace(count, "eq7")));
        edits.push(("remove", Change::Remove(count)));
    }
    for (name, change) in edits {
        if !matches!(change, Change::Add(_)) {
            verify_suffix_refusals(&mut desk.studio, target, count);
        }
        let old = desk.studio.playback.as_ref().unwrap().ctrl.clone();
        let first = hosts
            .iter()
            .map(|h| h.statuses()[0].clone())
            .collect::<Vec<_>>();
        let polarity = |i| if peer_trim && i != target { -1. } else { 1. };
        let gain = polarity(0) * 0.5f32.powi(counts[0] as i32);
        let second_gain = polarity(1) * counts.get(1).map_or(0., |n| 0.5 * 0.5f32.powi(*n as i32));
        let delay =
            *counts.iter().max().unwrap() * brotools_hosting::LEAD * brotools_hosting::wire::BLOCK;
        let start = old.reached() as usize - delay;
        if moving || panning {
            assert_eq!(start % 32, 13);
        }
        assert!(desk.studio.change_chain(target, change)?);
        let new = desk.studio.playback.as_ref().unwrap().ctrl.clone();
        assert!(!Arc::ptr_eq(&new, &old));
        let mut successors = Vec::new();
        for (host, old) in hosts.iter().zip(&first) {
            let clients = host.statuses();
            assert_eq!(clients.len(), 2);
            assert!(Arc::ptr_eq(old, &clients[0]) && !Arc::ptr_eq(old, &clients[1]));
            assert!(clients[0].is_processing());
            assert!(!clients[1].is_processing());
            successors.push(clients[1].clone());
        }
        let mut heard = 0;
        let mut joined = 0;
        let mut warmed = 0;
        let mut sought = None;
        while joined < 8 {
            if seeking && warmed == delay && sought.is_none() {
                // Full latency primed but not installed. A seek must discard
                // that history and start over from a different tick phase.
                assert!(!new.begun.load(Acquire));
                desk.studio.run(Action::Seek(SEEK as u64))?;
                assert!(matches!(new.pending_seek(), Ok(Some(_))));
                sought = Some(heard);
            }
            assert!(heard < 4 * RATE as usize, "replacement never started");
            // Force the shorter path's first Trim input 13 frames inside
            // a callback, then finish the full warm-up at a block boundary.
            let frames = if shorter_ride && warmed == 256 {
                243
            } else if shorter_ride && warmed == delay - 13 {
                13
            } else {
                256
            };
            let out = desk.rig.turn(
                |out, time, now| {
                    desk.ends.borrow_mut().0.as_mut().unwrap().render(
                        &mut out[..frames * 4],
                        time,
                        now,
                    )
                },
                |_, _, _| {},
            );
            let out = &out[..frames * 4];
            if sought == Some(heard) {
                assert!(!new.begun.load(Acquire));
                assert_eq!(old.reached() as usize, SEEK + out.len() / 4);
                assert!(new.pending_seek() == Ok(None));
            }
            for frame in out.as_chunks::<4>().0 {
                let at = if let Some(since) = sought {
                    let elapsed = heard - since;
                    // Exclude only the device pipeline after the discontinuity.
                    if elapsed < delay {
                        heard += 1;
                        continue;
                    }
                    SEEK + elapsed - delay
                } else {
                    start + heard
                };
                let expected = desk.music[at % desk.music.len()];
                let second = desk.music[(at - SHIFT) % desk.music.len()];
                let scale = |i: usize| {
                    if panning {
                        // Position rises from -0.75 to 0.75 over 251
                        // frames, then holds until the next jump.
                        let x = (at % 502).min(251) as f32;
                        let pos = -0.75 + 1.5 * x / 251.;
                        [1. - pos.max(0.), 1. + pos.min(0.)][i]
                    } else {
                        balance.map_or(1., |(_, factors, _)| factors[i])
                    }
                };
                let reference = match &uninterrupted {
                    Some(frames) if together => [0, 1].map(|i| {
                        let dry = if target == 0 {
                            expected[i] * gain
                        } else {
                            second[i] * second_gain
                        };
                        dry + frames[at][i] * scale(i)
                    }),
                    Some(frames) => frames[at],
                    None => [0, 1].map(|i| {
                        let a = expected[i] * gain;
                        let b = second[i] * second_gain;
                        if target == 0 {
                            a + b * scale(i)
                        } else {
                            a * scale(i) + b
                        }
                    }),
                };
                assert!(
                    (frame[0] - reference[0]).abs() < 1e-6
                        && (frame[1] - reference[1]).abs() < 1e-6,
                    "{counts:?}, {name} on {target}, callback frame {heard} at {start}: {:?} expected {reference:?}",
                    &frame[..2]
                );
                heard += 1;
            }
            let all_processing = successors.iter().all(|client| client.is_processing());
            if new.begun.load(Acquire) {
                assert!(all_processing);
                assert_eq!(warmed, delay);
                joined += 1;
            } else if all_processing && sought.is_none() {
                // Each test helper adds 1,536 frames. The old mix still
                // plays throughout, even with partial device blocks.
                assert!(first.iter().all(|client| client.is_processing()));
                warmed += out.len() / 4;
            }
            desk.poll();
            desk.look();
            thread::sleep(Duration::from_millis(6));
        }
        let verified = if let Some(since) = sought {
            assert!(heard - since >= delay + 8 * 256);
            assert_eq!(new.reached() as usize, SEEK + heard - since);
            eprintln!(
                "Matched {} frames after seek to {SEEK}",
                heard - since - delay
            );
            heard - delay
        } else {
            assert!(!seeking);
            assert_eq!(new.reached() as usize, start + heard + delay);
            heard
        };
        eprintln!(
            "Verified {verified} stereo frames, {warmed} primed for {counts:?}, peer Trim {peer_trim}, Balance {}, ride {panning}, fixed {companion:?}, {name} on {target}",
            balance.is_some()
        );
        // Desk polls playback without App::update. Follow the window's
        // retirement path only once the old renderer has really finished.
        let (retiring, _) = desk.studio.retiring.as_ref().unwrap();
        assert!(Arc::ptr_eq(&retiring.ctrl, &old));
        assert!(retiring.ctrl.done.load(Acquire));
        assert_ne!(new.beats.load(Acquire), 0);
        let active = desk.studio.playback.as_ref().unwrap();
        assert!(active.clock().is_none() && !active.failed());
        assert_eq!(active.stamp, desk.studio.hosts.stamp());
        if replace_and_remove && !matches!(name, "remove") {
            let mut remove = desk.studio.doc.clone().unwrap();
            remove.tracks[target].inserts.pop();
            assert!(desk.studio.hosted_edit(&remove).is_none());
        }
        desk.studio.retiring = None;
        desk.studio.open_out(RATE)?.sweep();
        for (host, active) in hosts.iter().zip(&successors) {
            assert_eq!(host.statuses().len(), 1);
            assert!(Arc::ptr_eq(&host.statuses()[0], active));
            assert_eq!(active.missed(), 0);
        }
    }
    if (balance.is_some() || companion.is_some()) && replace_and_remove {
        // No further render: a change followed by immediate restoration
        // can leave a glide in flight even when the UI values match.
        let other = 1 - target;
        let index = counts[other] + usize::from(matches!(companion, Some((_, false))));
        let live = desk.studio.playback.as_ref().unwrap().inserts[other][index]
            .as_ref()
            .unwrap();
        let slot = &desk.studio.doc.as_ref().unwrap().tracks[other].inserts[index];
        let mut changed = slot.clone();
        if panning {
            changed.moves.clear();
        } else {
            changed.params.clear();
        }
        let mut edited = desk.studio.doc.clone().unwrap();
        edited.tracks[target].inserts.push(Insert::new("trim"));
        assert!(desk.studio.hosted_edit(&edited).is_some());
        live.update(&changed);
        live.update(slot);
        assert!(desk.studio.hosted_edit(&edited).is_none());
    }
    Ok(())
}

#[test]
fn shared_hosts_keep_their_instances_and_transport_through_edits() -> Result<()> {
    use crate::desktop::plugins::Change;
    let (mut desk, plugs) = Desk::hosting_long(&["test/half", "test/half"])?;
    let first = desk.opened(&plugs, 0);
    let second = desk.opened(&plugs, 1);
    let kept = desk.kept(1).instance;
    desk.studio.run(Action::Play)?;
    desk.until("both hosted inserts playing", |s| {
        s.cursor > 4096 && !first.statuses().is_empty() && !second.statuses().is_empty()
    });
    let mut append = desk.studio.doc.clone().unwrap();
    append.tracks[0].inserts.push(Insert::new("trim"));
    assert!(desk.studio.hosted_edit(&append).is_none());
    for edit in [
        Change::Add("trim"),
        Change::Swap(0, 1),
        Change::Replace(0, "eq7"),
        Change::Remove(1),
    ] {
        let prior = desk.studio.playback.as_ref().unwrap().ctrl.clone();
        let at = prior.reached();
        assert!(desk.studio.change_chain(0, edit)?);
        assert!(!desk.studio.rack.serial_chain);
        assert!(desk.studio.playback.is_some(), "{}", desk.studio.status);
        desk.until("serial handoff", |s| {
            s.playback.as_ref().is_some_and(|p| {
                p.ctrl.begun.load(std::sync::atomic::Ordering::Acquire) && p.ctrl.reached() > at
            })
        });
        let next = &desk.studio.playback.as_ref().unwrap().ctrl;
        assert!(!Arc::ptr_eq(&prior, next));
        assert!(next.reached() > at);
        assert!(Arc::ptr_eq(&second, &plugs.hosting(kept).unwrap()));
    }
    // A new take must reject a structural edit before any successor is queued.
    let (mut recording, plugs) = Desk::hosting_long(&["test/half"])?;
    let _host = recording.opened(&plugs, 0);
    recording.arm(&[1]);
    recording.record()?;
    assert!(recording.studio.tape.live.is_some());
    assert!(
        recording
            .studio
            .change_chain(0, Change::Add("trim"))
            .is_err()
    );
    assert!(recording.studio.tape.live.is_some());
    assert_eq!(
        recording.studio.doc.as_ref().unwrap().tracks[0]
            .inserts
            .len(),
        1
    );
    assert!(!recording.studio.rack.serial_chain);
    Ok(())
}

#[test]
fn retiring_the_only_host_keeps_playback_moving() -> Result<()> {
    use crate::desktop::plugins::Change;
    for edit in [Change::Remove(0), Change::Replace(0, "trim")] {
        let (mut desk, plugs) = Desk::hosting_long(&["test/half"])?;
        let host = desk.opened(&plugs, 0);
        desk.studio.run(Action::Play)?;
        desk.until("host is playing", |s| {
            s.cursor > 4096 && !host.statuses().is_empty()
        });
        let reached = |d: &Desk| d.studio.playback.as_ref().map(|p| p.ctrl.reached());
        let at = reached(&desk).unwrap();
        assert!(desk.studio.change_chain(0, edit)?);
        assert!(desk.studio.playback.is_some(), "{}", desk.studio.status);
        desk.step(16);
        assert!(reached(&desk).is_some_and(|end| end > at));
        assert!(Studio::native_chain(desk.studio.doc.as_ref().unwrap()));
    }
    Ok(())
}
#[test]
fn a_player_keeps_the_stamp_of_what_it_was_made_with() -> Result<()> {
    // It is made without the plug-in, which opens before playback begins. Where the
    // computer stood still, it can be open already, and then another is made.
    let mut tries = 0;
    let (mut desk, plugs, player, made) = loop {
        let (mut desk, plugs) = Desk::hosting(&["test/half"])?;
        let doc = desk.studio.doc.clone().unwrap();
        let player = desk.studio.player(&doc)?;
        let made = desk.studio.hosts.stamp();
        if plugs.hosting(desk.kept(0).instance).is_none() {
            break (desk, plugs, player, made);
        }
        tries += 1;
        assert!(tries < 10);
    };
    let since = Instant::now();
    while plugs.stamp() == made.plugins {
        assert!(since.elapsed() < LIMIT);
        thread::sleep(Duration::from_millis(5));
    }
    desk.studio.roll(player, None, Default::default(), None)?;
    let playing = desk.studio.playback.as_ref().unwrap();
    assert_eq!((playing.stamp, desk.studio.prepared.4), (made, made));
    let hosting = plugs.hosting(desk.kept(0).instance).unwrap();
    assert!(hosting.statuses().is_empty());
    // A pause does not make that the right one.
    desk.studio.run(Action::Pause)?;
    desk.studio.run(Action::Play)?;
    assert_eq!(desk.studio.prepared.4.plugins, plugs.stamp());
    assert_eq!(desk.studio.prepared.4.hardware, made.hardware);
    desk.until("plays", |_| !hosting.statuses().is_empty());
    Ok(())
}
#[test]
fn a_render_that_waits_for_a_plug_in_can_be_cancelled() -> Result<()> {
    let (mut desk, plugs) = Desk::hosting(&["test/hang/3"])?;
    desk.opened(&plugs, 0);
    desk.studio.run(Action::Play)?;
    desk.until("plays", |s| s.cursor > 2_000);
    let mut doc = desk.studio.doc.clone().unwrap();
    let capture = desk.studio.hosts.capture(&doc);
    let watch = brotools_engine::Watch::default();
    watch.cancel();
    let since = Instant::now();
    let told = capture.insist(&mut doc, Some(&watch)).unwrap_err();
    assert!(told.is::<brotools_engine::Cancelled>());
    assert!(since.elapsed() < Duration::from_millis(500));
    Ok(())
}

/// Two answer a save, one of them late. The other is gone from the session by then.
#[test]
fn a_save_has_what_was_said_by_one_that_is_gone_since() -> Result<()> {
    let (mut desk, plugs) = Desk::hosting_long(&["test/learn/40", "test/heavy/900"])?;
    let first = desk.opened(&plugs, 0);
    desk.opened(&plugs, 1);
    desk.studio.run(Action::Play)?;
    desk.learns(&first);
    let old = Session::load(&desk.studio.path)?;
    assert!(old.tracks[0].inserts.is_empty());
    let instance = desk.kept(0).instance;
    desk.studio.run(Action::Save(false))?;
    let mut doc = desk.studio.doc.clone().unwrap();
    doc.tracks[0].inserts.clear();
    let (path, pool) = (desk.studio.path.clone(), desk.studio.pool.clone());
    desk.studio.refresh(doc, path, pool)?;
    desk.look();
    assert!(plugs.hosting(instance).is_none() && desk.studio.hosts.is_asking());
    drop(first);
    desk.until("saved", |s| !s.hosts.is_asking());
    let told = &desk.studio.status;
    assert!(
        told.starts_with("Saved · ") && !told.contains("did not answer"),
        "{told}"
    );
    let saved = Session::load(&desk.studio.path)?;
    let kept = saved.tracks[0].inserts[0].foreign.as_ref().unwrap();
    assert_eq!(kept.state, level(0.25));
    // It is still gone from the open one, which is not saved.
    assert!(
        desk.studio.doc.as_ref().unwrap().tracks[0]
            .inserts
            .is_empty()
    );
    assert!(desk.studio.dirty());
    Ok(())
}
/// Settings of a plug-in go through files, and the steps of the drum machine play.
#[test]
fn settings_have_files_and_drums_have_steps() -> Result<()> {
    use brotools_engine::{
        Track, midi,
        plugins::{CHOICE, Sequence},
    };
    use host_presets::Ask;
    let (mut desk, plugs) = Desk::hosting(&["test/learn/1000000"])?;
    let dir = tempfile::tempdir()?;
    desk.studio.rack.shelf = presets::Shelf::at(dir.path());
    let steps = desk.studio.history.done();
    let turn = |desk: &mut Desk, to: f64| {
        let mut insert = desk.studio.doc.as_ref().unwrap().tracks[0].inserts[0].clone();
        insert.foreign.as_mut().unwrap().values.insert(LEVEL, to);
        desk.studio.edit_insert(0, 0, insert);
        desk.studio.rest_mix();
    };
    desk.opened(&plugs, 0);
    turn(&mut desk, 0.75);
    desk.studio.open_rack_at(0, 0);
    let ask = |desk: &mut Desk, name: Option<&str>, ask: Ask| {
        let mut rack = desk.studio.rack.open[0].clone();
        rack.question = name.map(|typed| plugins::Question::Name {
            typed: typed.into(),
            error: String::new(),
        });
        desk.studio.status.clear();
        desk.studio.answer_hosted(&mut rack, ask).unwrap();
        desk.studio.rack.open[0] = rack;
        while desk.studio.rack.wanted.is_some() {
            let studio = &mut desk.studio;
            let _ = desk
                .ctx
                .run(Default::default(), |ctx| studio.poll_hosted(ctx));
            thread::sleep(Duration::from_millis(2));
        }
        let own = &desk.studio.rack.open[0].question;
        let error = match own {
            Some(plugins::Question::Name { error, .. }) => error.clone(),
            _ => String::new(),
        };
        format!("{}{error}", desk.studio.status)
    };
    assert_eq!(
        ask(&mut desk, Some("Loud"), Ask::SaveAs(None)),
        "Saved Loud"
    );
    // A file that is there is never replaced unasked.
    let told = ask(&mut desk, Some("Loud"), Ask::SaveAs(None));
    assert!(told.contains("exist already"), "{told}");
    turn(&mut desk, 0.25);
    ask(&mut desk, None, Ask::Compare);
    desk.opened(&plugs, 0);
    assert_eq!(desk.kept(0).values.get(LEVEL), Some(0.75));
    ask(&mut desk, None, Ask::Compare);
    desk.opened(&plugs, 0);
    assert_eq!(desk.kept(0).values.get(LEVEL), Some(0.25));
    ask(&mut desk, None, Ask::Step(1));
    assert_eq!(desk.kept(0).values, Default::default());
    desk.opened(&plugs, 0);
    ask(&mut desk, None, Ask::Step(1));
    assert_eq!(desk.kept(0).values.get(LEVEL), Some(0.75));
    while desk.studio.history.done() > steps {
        desk.studio.run(Action::Undo(false))?;
    }
    let back = desk.kept(0).values.get(LEVEL);
    assert!(back.is_none_or(|v| v == 0.5), "{back:?}");
    // A damaged one is refused by its name.
    desk.opened(&plugs, 0);
    let folder = std::fs::read_dir(dir.path().join("Settings/Hosted"))?;
    let folder = folder.flatten().next().unwrap().path();
    std::fs::write(folder.join("Broken.bropreset"), "{\"version\": 1, \"format")?;
    let broken = Ask::Take(Some(folder.join("Broken.bropreset")));
    let told = ask(&mut desk, None, broken);
    assert_eq!(told, "Error · the settings file “Broken” is damaged");

    let mut drums = Track::auxiliary("Drums".into());
    drums.routing.auxiliary = false;
    drums.inserts = vec![Insert::new("drums")];
    let mut own = Sequence {
        on: true,
        ..Sequence::default()
    };
    // The second pattern has its kick on every other beat.
    own.set(1, 0, 0, 127);
    own.set(1, 0, 8, 60);
    drums.inserts[0].sequence = Some(Box::new(own));
    let event = |tick, status, data: &[u8]| midi::Event {
        tick,
        status,
        meta: None,
        data: data.to_vec(),
        was: None,
    };
    let end = midi::Event {
        meta: Some(0x2f),
        ..event(1_920, 0xff, &[])
    };
    drums.midi = Some(midi::MidiTrack {
        patch: Default::default(),
        format: 1,
        ppq: 480,
        events: vec![
            event(0, 0x90, &[CHOICE + 1, 100]),
            event(1_920, 0x80, &[CHOICE + 1, 0]),
            end,
        ]
        .into(),
    });
    let mut doc = desk.studio.doc.clone().unwrap();
    doc.tracks = vec![drums];
    for (swing, expected) in [(0, 6000), (50, 7000), (100, 8000)] {
        let mut test = doc.clone();
        let sequence = test.tracks[0].inserts[0].sequence.as_mut().unwrap();
        sequence.swing = swing;
        sequence.set(1, 0, 0, 0);
        sequence.set(1, 0, 1, 100);
        let saved: Session = serde_json::from_slice(&serde_json::to_vec(&test)?)?;
        assert_eq!(saved, test);
        let path = dir.path().join(format!("Swing-{swing}.wav"));
        saved.prepare(&desk.studio.path)?.bounce(&path)?;
        let mut samples = hound::WavReader::open(path)?.into_samples::<f32>();
        let start = samples.position(|v| v.unwrap().abs() > 0.0001).unwrap() / 2;
        assert!(
            (expected..expected + 32).contains(&start),
            "{swing}: {start}"
        );
    }
    let text = serde_json::to_string(&doc)?;
    assert_eq!(serde_json::from_str::<Session>(&text)?, doc);
    let out = dir.path().join("Beat.wav");
    doc.prepare(&desk.studio.path)?.bounce(&out)?;
    let all = hound::WavReader::open(out)?.into_samples::<f32>();
    let all = all.collect::<std::result::Result<Vec<_>, _>>()?;
    let all = all.as_chunks::<2>().0;
    // At 120 beats a minute, a beat is half a second.
    let loud = |second: f32| {
        let from = (second * RATE as f32) as usize;
        let all = all[from..from + 2_000].iter();
        all.map(|f| f[0].abs()).fold(0., f32::max)
    };
    let (first, soft) = (loud(0.), loud(1.));
    assert!(
        first > 0.1 && soft > 0.01 && soft < first / 2.,
        "{first} {soft}"
    );
    assert!(loud(0.5) < first / 5. && loud(1.6) < soft);
    Ok(())
}

/// Printed in time and at the level that was set, also backwards. One that does not open,
/// crashes or hangs leaves the session as it was, and a wait for it can be ended.
#[test]
fn audiosuite_prints_plug_ins_of_others_and_lives_through_their_failures() -> Result<()> {
    let mut desk = Desk::new()?;
    desk.studio.hosts.for_tests(Plugs::for_tests(program()?));
    let samples = |path: &Path| -> Result<Vec<f32>> {
        let all = hound::WavReader::open(path)?.into_samples::<f32>();
        Ok(all.collect::<std::result::Result<Vec<_>, _>>()?)
    };
    let folder = desk.studio.path.parent().ok_or("no folder")?.to_owned();
    let count = || Ok::<_, std::io::Error>(std::fs::read_dir(&folder)?.count());
    let was = samples(&folder.join("Backing.wav"))?;
    let choose = |desk: &mut Desk, id: &str| -> Result<String> {
        let insert = Insert {
            foreign: Some(Foreign {
                format: "clap".into(),
                id: id.into(),
                name: "Other".into(),
                ..Foreign::default()
            }),
            ..Insert::default()
        };
        desk.studio
            .open_audiosuite(audiosuite::Choice::Other(Box::new(insert)));
        desk.studio.set_first(LEVEL, 0.25);
        desk.studio.selection = Some((0, 0));
        let since = Instant::now();
        loop {
            desk.studio.poll_audiosuite(&desk.ctx);
            match desk.studio.render_first(false) {
                Err(e) if since.elapsed() < LIMIT && e.to_string().contains("open") => {
                    if e.to_string().contains("no plug-in") {
                        return Ok(e.to_string());
                    }
                }
                Err(e) => return Ok(e.to_string()),
                Ok(()) => return Ok(String::new()),
            }
            thread::sleep(Duration::from_millis(5));
        }
    };
    let wait = |desk: &mut Desk| {
        let since = Instant::now();
        while desk.studio.suites.busy() {
            assert!(since.elapsed() < LIMIT);
            thread::sleep(Duration::from_millis(5));
            desk.studio.poll_audiosuite(&desk.ctx);
        }
        desk.studio.status.clone()
    };
    // Later than a block by itself, and heard in its place.
    assert_eq!(choose(&mut desk, "test/late/300")?, "");
    assert_eq!(wait(&mut desk), "Rendered 1 new audio file");
    let clip = desk.clips(0)[0].clone();
    assert!(
        clip.media.to_string_lossy().contains("-Other_01"),
        "{clip:?}"
    );
    let now = samples(&folder.join(&clip.media))?;
    assert_eq!(now.len(), was.len());
    for (n, (now, was)) in now.iter().zip(&was).enumerate() {
        assert!((now - was / 4.).abs() < 1e-6, "{n}: {now} {was}");
    }
    desk.studio.preview_first(false)?;
    assert!(desk.studio.suites.previews());
    desk.studio.quiet_audiosuite();
    desk.studio.preview_first(true)?;
    wait(&mut desk);
    assert!(desk.studio.suites.previews(), "{}", desk.studio.status);
    desk.studio.quiet_audiosuite();

    // Each clip begins with the settings of the window, which this one leaves after three
    // blocks. From then on it also rings for longer, into the blank time.
    let mut doc = desk.studio.doc.clone().unwrap();
    let mut two = [
        doc.tracks[0].clips[0].clone(),
        doc.tracks[0].clips[0].clone(),
    ];
    for (clip, at) in two.iter_mut().zip([6_000, 20_000]) {
        (clip.start, clip.offset, clip.frames) = (at, at, 5_000);
    }
    let was = samples(&folder.join(&two[0].media))?;
    doc.tracks[0].clips = two.into();
    let (path, pool) = (desk.studio.path.clone(), desk.studio.pool.clone());
    for reverse in [false, true] {
        desk.studio
            .refresh(doc.clone(), path.clone(), pool.clone())?;
        let mut span = tools::Span::new(0, 0);
        span.extend(0, 30_000);
        desk.studio.span = Some(span);
        desk.studio.turn_first(reverse);
        assert_eq!(choose(&mut desk, "test/moves/3")?, "");
        assert_eq!(wait(&mut desk), "Rendered 2 new audio files");
        for (clip, at) in desk.clips(0).iter().zip([6_000, 20_000]) {
            assert_eq!(clip.frames, 9_800);
            assert_eq!(clip.start, if reverse { at - 4_800 } else { at });
            let now = samples(&folder.join(&clip.media))?;
            // With the handle at the side where it does not ring.
            let (now, from) = (now.as_chunks::<2>().0, clip.start - clip.offset);
            let input = match reverse {
                true => 4_800..now.len(),
                false => 0..now.len() - 4_800,
            };
            for n in input {
                let turn = if reverse { now.len() - 1 - n } else { n };
                let level = if turn < 3 * 128 { 0.25 } else { 0.125 };
                let was = was[(from as usize + n) * 2] * level;
                assert!((now[n][0] - was).abs() < 1e-6, "{reverse} {at} {n}");
            }
        }
    }
    desk.studio.span = None;

    let (doc, files) = (desk.studio.doc.clone(), count()?);
    let told = choose(&mut desk, "test/nothing")?;
    assert!(told.contains("there is no plug-in"), "{told}");
    assert_eq!(choose(&mut desk, "test/crash/3")?, "");
    let told = wait(&mut desk);
    assert!(told.contains("Other on AudioSuite crashed"), "{told}");
    assert_eq!(choose(&mut desk, "test/hang/3")?, "");
    thread::sleep(Duration::from_millis(300));
    let since = Instant::now();
    desk.studio.cancel_suite();
    let told = wait(&mut desk);
    assert_eq!(told, "Rendering cancelled · nothing was changed");
    assert!(since.elapsed() < Duration::from_secs(5));
    assert!(desk.studio.doc == doc && count()? == files);
    Ok(())
}
#[test]
fn a_control_of_others_is_written_kept_and_bounced_to_the_sample() -> Result<()> {
    use riding::What;
    let (mut desk, plugs) = Desk::hosting_long(&["test/half"])?;
    let hosting = desk.opened(&plugs, 0);
    let what = What::Plugin(0, LEVEL);
    desk.studio.enable_plugs(0, &[what], true)?;
    assert_eq!(desk.kept(0).values.get(LEVEL), Some(0.5));
    let track = |s: &Studio| s.doc.as_ref().unwrap().tracks[0].clone();
    assert_eq!(what.name(&track(&desk.studio)), "A Echo Level");
    // A hand turns it while the session plays, in latch.
    let doc = desk.studio.doc.as_mut().unwrap();
    doc.tracks[0].props.automation.mode = brotools_engine::AutomationMode::Latch;
    desk.studio.run(Action::Play)?;
    desk.until("plays", |s| {
        s.cursor > 5_000 && !hosting.statuses().is_empty()
    });
    let mut next = track(&desk.studio).inserts[0].clone();
    next.foreign.as_mut().unwrap().values.insert(LEVEL, 0.75);
    desk.studio.turn_plugs(0, 0, &next);
    let at = desk.studio.cursor;
    desk.until("goes on", |s| s.cursor > at + 5_000);
    desk.studio.run(Action::Stop)?;
    desk.until("ends", |s| s.playback.is_none());
    let key = LEVEL.to_string();
    let points = track(&desk.studio).inserts[0].moves[&key].clone();
    assert!(points.iter().any(|p| p.gain == 0.75), "{points:?}");
    // Other points, in a file that is opened again and written as sound.
    let doc = desk.studio.doc.as_mut().unwrap();
    let point = |frame, gain| brotools_engine::GainPoint {
        frame,
        gain,
        step: false,
    };
    let points = [point(3_000, 0.25), point(9_000, 1.), point(15_000, 0.)];
    doc.tracks[0].inserts[0].moves = [(key, points.to_vec().into())].into();
    let dir = tempfile::tempdir()?;
    let [with, without, file] =
        ["with.wav", "without.wav", "Kept.brotools"].map(|n| dir.path().join(n));
    let text = serde_json::to_string(&*doc)?;
    std::fs::write(&file, &text)?;
    let mut doc = serde_json::from_str::<Session>(&text)?;
    assert_eq!(doc.tracks[0].inserts, track(&desk.studio).inserts);
    let (path, range) = (desk.studio.path.clone(), Some(0..20_000));
    let mut pool = desk.studio.pool.clone();
    pool.hosts = Some(Arc::new(plugs.clone()));
    doc.bounce_file(&path, &mut pool, &with, range.clone())?;
    doc.tracks[0].inserts.clear();
    doc.bounce_file(&path, &mut pool, &without, range)?;
    let read = |p| -> Result<Vec<f32>> {
        Ok(hound::WavReader::open(p)?
            .into_samples()
            .collect::<std::result::Result<_, _>>()?)
    };
    let (with, without) = (read(with)?, read(without)?);
    assert!(without.iter().any(|x| x.abs() > 0.1) && with.len() == without.len());
    for (n, (x, plain)) in with.iter().zip(&without).enumerate() {
        let frame = (n / 2) as f32;
        let level = match frame {
            f if f < 3_000. => 0.25,
            f if f < 9_000. => 0.25 + (f - 3_000.) / 8_000.,
            f => (1. - (f - 9_000.) / 6_000.).max(0.),
        };
        // It is looked at every 32 samples.
        assert!(
            (x - plain * level).abs() <= plain.abs() * 32. / 6_000. + 1e-4,
            "{n} {x} {plain}"
        );
    }
    // One that moves its control by itself, to half of the range, is brought back.
    let mut insert = track(&desk.studio).inserts[0].clone();
    let points = insert.moves.values_mut().next().unwrap();
    *points = vec![point(0, 0.75)].into();
    let own = insert.foreign.as_mut().unwrap();
    (own.id, own.instance) = ("test/moves/20".into(), 0);
    doc.tracks[0].inserts = vec![insert];
    let again = dir.path().join("again.wav");
    doc.bounce_file(&path, &mut pool, &again, Some(0..20_000))?;
    let again = read(again)?;
    for (n, (x, plain)) in again.iter().zip(&without).enumerate() {
        let level = match n / 2 {
            0..2_560 => 0.75,
            2_560..2_688 => continue,
            _ => 0.375,
        };
        assert!((x - plain * level).abs() < 1e-5, "{n} {x} {plain}");
    }
    assert_eq!(desk.kept(0).values.get(LEVEL), Some(0.5));
    Ok(())
}
#[test]
fn what_is_moved_in_the_window_of_a_plug_in_is_written() -> Result<()> {
    let (mut desk, plugs) = Desk::hosting_long(&["test/window"])?;
    let hosting = desk.opened(&plugs, 0);
    let what = riding::What::Plugin(0, LEVEL);
    desk.studio.enable_plugs(0, &[what], true)?;
    let doc = desk.studio.doc.as_mut().unwrap();
    doc.tracks[0].props.automation.mode = brotools_engine::AutomationMode::Touch;
    desk.studio.run(Action::Play)?;
    desk.until("plays", |s| {
        s.cursor > 5_000 && !hosting.statuses().is_empty()
    });
    // It comes with ours, and a hand in it turns the control from 0.5 to 0.75.
    desk.studio.open_rack_at(0, 0);
    desk.until("is held", |s| s.rack.holding());
    desk.until("is let go", |s| !s.rack.holding());
    let at = desk.studio.cursor;
    desk.until("goes on", |s| s.cursor > at + 20_000);
    assert_eq!(hosting.pane(), brotools_hosting::wire::Pane::Open);
    // It goes with ours as well, and what was moved right before that counts.
    desk.studio.settle_owns();
    assert_eq!(hosting.pane(), brotools_hosting::wire::Pane::Closed);
    desk.studio.rack.clear();
    let at = desk.studio.cursor;
    desk.until("goes on", |s| s.cursor > at + 5_000);
    assert_eq!(hosting.statuses().last().unwrap().state(), State::Running);
    desk.studio.run(Action::Stop)?;
    desk.until("ends", |s| s.playback.is_none());
    let track = &desk.studio.doc.as_ref().unwrap().tracks[0];
    let points = &track.inserts[0].moves[&LEVEL.to_string()];
    let most = points.iter().map(|p| p.gain).fold(0., f32::max);
    // Touch goes back to where it was, both times.
    let is = |x: f32| points.iter().any(|p| p.gain == x);
    assert!(is(0.75) && most == 0.9, "{points:?}");
    assert_eq!(points.last().unwrap().gain, 0.5, "{points:?}");
    Ok(())
}

#[path = "hosted_instrument_tests.rs"]
mod instrument;
