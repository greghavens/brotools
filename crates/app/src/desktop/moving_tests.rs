//! Plug-ins that move by themselves, as the window has them heard.
use super::{hear::tests::Room, *};
use brotools_engine::{
    AutomationMode, GainPoint,
    plugins::{BYPASS, Insert, spec},
};

/// A trim whose gain has these values in dB, in straight lines.
fn trim(points: &[(u64, f32)]) -> Insert {
    let gain = &spec("trim").unwrap().params[0];
    let point = |&(frame, value): &(u64, f32)| GainPoint {
        frame,
        gain: gain.spot(value),
        step: false,
    };
    let mut insert = Insert::new("trim");
    let points = points.iter().map(point).collect();
    insert.moves.insert(gain.id.into(), points);
    insert
}
/// What leaves the plug-ins of this track, once it has settled.
fn level(room: &mut Room, i: usize) -> f32 {
    room.step(6);
    room.studio.meters.clear();
    room.step(4);
    room.level(i)[0][0]
}
#[track_caller]
fn near(is: f32, wanted: f32) {
    assert!((is / wanted - 1.).abs() < 0.02, "{is} instead of {wanted}");
}

#[test]
fn a_plug_in_goes_off_and_on_with_the_automation_of_its_track() -> Result<()> {
    let mut room = Room::new()?;
    let ramp = trim(&[(0, -20.), (4_000, -20.), (12_000, 0.)]);
    room.studio.doc.as_mut().unwrap().tracks[0].inserts = vec![ramp];
    room.play()?;
    let low = level(&mut room, 0);
    let ask = |room: &mut Room, mode| room.studio.answer(0, tracks::Ask::Automation(mode));
    ask(&mut room, AutomationMode::Off);
    assert!(room.studio.playback.is_some());
    room.step(50);
    near(level(&mut room, 0), low);
    ask(&mut room, AutomationMode::Read);
    near(level(&mut room, 0), low * 10.);
    Ok(())
}
#[test]
fn a_suspended_plug_in_control_needs_no_updates_from_the_window() -> Result<()> {
    let mut room = Room::new()?;
    let trim = trim(&[(0, -20.)]);
    room.studio.doc.as_mut().unwrap().tracks[0].inserts = vec![trim.clone()];
    room.play()?;
    // The same backing plays on both tracks. Measure both on the same
    // blocks because the backing level changes as the session plays.
    let ratio = |room: &mut Room| level(room, 0) / room.level(1)[0][0];
    near(ratio(&mut room), 0.1);
    let toggle = |room: &mut Room| {
        room.studio.answer(
            0,
            tracks::Ask::Suspend(What::Plugin(0, 0), egui::Modifiers::COMMAND),
        )
    };
    toggle(&mut room);
    near(ratio(&mut room), 1.);
    let doc = room.studio.doc.as_ref().unwrap();
    assert_eq!(doc.tracks[0].inserts[0].moves, trim.moves);
    assert!(!room.studio.riding.leads(doc));
    toggle(&mut room);
    near(ratio(&mut room), 0.1);
    Ok(())
}
#[test]
fn a_suspended_gain_leaves_live_bypass_changes_running() -> Result<()> {
    let mut room = Room::new()?;
    room.studio.doc.as_mut().unwrap().tracks[0].inserts = vec![trim(&[(0, -20.)])];
    room.play()?;
    room.studio.answer(
        0,
        tracks::Ask::Suspend(What::Plugin(0, 0), egui::Modifiers::COMMAND),
    );
    room.step(8);
    let doc = room.studio.doc.as_mut().unwrap();
    let riding = &room.studio.riding;
    assert!(!riding.leads(doc));
    let path = vec![
        GainPoint {
            frame: 0,
            gain: 0.,
            step: true,
        },
        GainPoint {
            frame: 48000,
            gain: 1.,
            step: true,
        },
    ];
    doc.tracks[0].inserts[0]
        .moves
        .insert(BYPASS.into(), path.into());
    assert!(riding.leads(doc));
    assert!(!riding.insert_now(doc, 0, 0, 0).bypass);
    assert!(riding.insert_now(doc, 0, 0, 48000).bypass);
    doc.tracks[0].inserts[0].moves.remove(BYPASS);
    assert!(!riding.leads(doc));
    Ok(())
}

#[test]
fn an_input_goes_through_plug_ins_as_they_are_at_the_cursor() -> Result<()> {
    let mut room = Room::new()?;
    let half = -20. * 2f32.log10();
    let ramp = trim(&[(0, half), (4_000, half), (8_000, 0.)]);
    room.studio.doc.as_mut().unwrap().tracks[2].inserts = vec![ramp];
    room.press(2, arm::Press::Record);
    let heard = |room: &mut Room| {
        let out = room.step(20);
        out[0]
    };
    near(heard(&mut room), 0.15);
    let made = Arc::as_ptr(room.studio.ears.gates().as_ref().unwrap()).cast::<u8>();
    room.studio.cursor = 9_000;
    near(heard(&mut room), 0.3);
    room.studio.cursor = 0;
    near(heard(&mut room), 0.15);
    // The same strips do it all.
    let now = Arc::as_ptr(room.studio.ears.gates().as_ref().unwrap()).cast::<u8>();
    assert_eq!(made, now);
    // With the automation off it stands where it was then.
    let ask = tracks::Ask::Automation(AutomationMode::Off);
    room.studio.answer(2, ask);
    room.studio.cursor = 9_000;
    near(heard(&mut room), 0.15);
    Ok(())
}
#[test]
fn a_click_that_is_off_stays_silent_whatever_moves() {
    let mut click = Insert::new("click");
    let open = [GainPoint {
        frame: 0,
        gain: 0.,
        step: true,
    }];
    click.moves.insert(BYPASS.into(), open.to_vec().into());
    let own = click::Click::default();
    assert!(!own.heard(&click).bypass);
    let off = click::Click { on: false, ..own };
    // Even one that was bypassed, as its automation would let it sound.
    for bypass in [false, true] {
        click.bypass = bypass;
        let heard = off.heard(&click);
        assert!(heard.bypass && !heard.is_ridden());
    }
}
#[test]
fn a_click_turned_on_while_it_plays_goes_by_its_automation() -> Result<()> {
    for (stored, moved) in [(false, 0.), (false, 1.), (true, 0.), (true, 1.)] {
        let mut room = Room::new()?;
        let doc = room.studio.doc.as_mut().unwrap();
        doc.tracks[0].mute = true;
        doc.tracks[1].mute = true;
        let mut click = Insert::new("click");
        click.bypass = stored;
        let point = GainPoint {
            frame: 0,
            gain: moved,
            step: true,
        };
        click.moves.insert(BYPASS.into(), vec![point].into());
        doc.tracks[2].inserts = vec![click];
        room.studio.click.on = false;
        room.play()?;
        // Nothing of the first beat is heard.
        let loud = |room: &mut Room, blocks| {
            let mut all = (0..blocks).flat_map(|_| room.step(1));
            all.any(|x| x.abs() > 1e-6)
        };
        assert!(!loud(&mut room, 20), "{stored} {moved}");
        room.studio.turn_click();
        assert_eq!(loud(&mut room, 100), moved < 0.5, "{stored} {moved}");
    }
    Ok(())
}
#[test]
fn a_group_writes_the_same_copy_of_a_plug_in_in_any_slot() -> Result<()> {
    let mut room = Room::new()?;
    let doc = room.studio.doc.as_mut().unwrap();
    let own = || trim(&[(0, 0.)]);
    doc.tracks[0].inserts = vec![own(), own()];
    doc.tracks[1].inserts = vec![Insert::new("verb"), own(), own()];
    let mut group = brotools_engine::Group::new(1, "Band");
    group.attributes = Some([brotools_engine::Attribute::Plugin(1)].into());
    doc.grouping.groups.push(group);
    for track in &mut doc.tracks[..2] {
        track.props.groups.insert(1);
        track.props.automation.mode = AutomationMode::Touch;
    }
    let all = brotools_engine::plugins::spec(&doc.tracks[0].inserts[0].plugin).unwrap();
    let id = doc.tracks[0].inserts[0]
        .moves
        .keys()
        .next()
        .unwrap()
        .clone();
    let place = all.params.iter().position(|p| p.id == id).unwrap();
    let before = doc.clone();
    room.play()?;
    room.step(10);
    let what = riding::What::Plugin(1, place.try_into()?);
    room.studio.turn_control(0, what, 0.25)?;
    room.step(10);
    room.studio.let_go(|_, _| true);
    room.step(10);
    let doc = room.studio.doc.as_ref().unwrap();
    for (i, slot, moves) in [(0, 0, false), (0, 1, true), (1, 1, false), (1, 2, true)] {
        let moved = |d: &Session| d.tracks[i].inserts[slot].moves[&id].clone();
        assert_eq!(moved(doc) != moved(&before), moves, "{i} {slot}");
    }
    Ok(())
}
