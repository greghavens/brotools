use super::super::tools::tests::Window;
use super::*;
use egui::{Event, Key as Letter, Modifiers};
use zooming::Look;

fn press(w: &mut Window, key: Letter, modifiers: Modifiers) {
    for pressed in [true, false] {
        w.frame(vec![Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        }]);
    }
}
fn select(w: &mut Window, tracks: std::ops::RangeInclusive<usize>) {
    w.studio.selection = None;
    w.studio.span = Some(tools::Span::over(tracks, &(12_000..24_000)));
}
fn height(w: &Window, track: usize) -> f32 {
    w.studio
        .heights
        .get(&track)
        .copied()
        .unwrap_or(tracks::MEDIUM)
}
#[test]
fn the_key_goes_to_the_selection_and_back() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.look(Look::Closer(1.5));
    let was = w.studio.sight();
    w.studio.heights.insert(0, 43.);
    select(&mut w, 0..=0);
    // Without the focus the letter has no such meaning.
    press(&mut w, Letter::E, Modifiers::NONE);
    assert!(!w.studio.zooming.toggle.on());
    w.studio.board.focus_on(focus::Focus::Commands);
    press(&mut w, Letter::E, Modifiers::NONE);
    assert!(w.studio.zooming.toggle.on());
    assert!((w.studio.sight().visible() - 12_000.).abs() < 1.);
    assert_eq!(height(&w, 0), w.studio.zooming.deep);
    assert_eq!(height(&w, 1), tracks::MEDIUM);
    press(&mut w, Letter::E, Modifiers::NONE);
    assert!(!w.studio.zooming.toggle.on());
    assert!((w.studio.sight().visible() - was.visible()).abs() < 1.);
    assert_eq!((height(&w, 0), height(&w, 1)), (43., tracks::MEDIUM));
    // Alt does the same, and Alt and Shift stay in the new view.
    press(&mut w, Letter::E, Modifiers::ALT);
    assert!(w.studio.zooming.toggle.on());
    press(&mut w, Letter::E, Modifiers::ALT | Modifiers::SHIFT);
    assert!(!w.studio.zooming.toggle.on());
    assert!((w.studio.sight().visible() - 12_000.).abs() < 1.);
    assert_eq!(height(&w, 0), w.studio.zooming.deep);
    Ok(())
}
#[test]
fn the_last_state_is_kept_until_it_is_cleared() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.zooming.toggle.choices = Choices {
        across: Across::LastUsed,
        high: High::LastUsed,
        ..Default::default()
    };
    select(&mut w, 0..=0);
    // Nothing is stored yet, so nothing moves.
    let was = w.studio.sight();
    w.studio.toggle_zoom();
    assert_eq!(w.studio.sight(), was);
    w.studio.show_from(15_000., 6_000.);
    w.studio.heights.insert(0, 193.);
    w.studio.grid = Grid::Sixteenth;
    w.studio.toggle_zoom();
    assert_eq!(w.studio.sight(), was);
    assert_eq!((height(&w, 0), w.studio.grid), (tracks::MEDIUM, Grid::Slip));
    w.studio.toggle_zoom();
    assert!((w.studio.sight().visible() - 6_000.).abs() < 1.);
    assert_eq!((height(&w, 0), w.studio.grid), (193., Grid::Sixteenth));
    w.studio.toggle_out(false);
    w.studio.toggle_zoom();
    assert_eq!(w.studio.sight(), was);
    assert_eq!((height(&w, 0), w.studio.grid), (tracks::MEDIUM, Grid::Slip));
    // One grid for both, if that is wanted.
    w.studio.toggle_zoom();
    w.studio.zooming.toggle.choices.own_grid = false;
    w.studio.grid = Grid::Quarter;
    w.studio.toggle_zoom();
    assert_eq!(w.studio.grid, Grid::Quarter);
    Ok(())
}
#[test]
fn heights_follow_the_selection_to_another_track() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.heights.insert(1, 61.);
    select(&mut w, 0..=0);
    w.studio.toggle_zoom();
    let high = w.studio.zooming.deep;
    let zoom = w.studio.zoom;
    select(&mut w, 1..=1);
    w.frame(vec![]);
    assert_eq!((height(&w, 0), height(&w, 1)), (tracks::MEDIUM, high));
    assert_eq!(w.studio.zoom, zoom);
    // A length alone changes nothing.
    w.studio.span = Some(tools::Span::over(1..=1, &(12_000..13_000)));
    w.frame(vec![]);
    assert_eq!(w.studio.zoom, zoom);
    // Tracks that would share the window stay as they are.
    select(&mut w, 0..=1);
    w.frame(vec![]);
    assert_eq!((height(&w, 0), height(&w, 1)), (tracks::MEDIUM, high));
    w.studio.toggle_zoom();
    assert_eq!((height(&w, 0), height(&w, 1)), (tracks::MEDIUM, 61.));
    // Without the choice the first track stays high.
    w.studio.zooming.toggle.choices.follow = false;
    select(&mut w, 0..=0);
    w.studio.toggle_zoom();
    select(&mut w, 1..=1);
    w.frame(vec![]);
    assert_eq!((height(&w, 0), height(&w, 1)), (high, 61.));
    Ok(())
}
#[test]
fn tracks_share_the_window() -> Result<()> {
    let mut w = Window::new()?;
    select(&mut w, 0..=1);
    w.studio.toggle_zoom();
    let half = w.studio.zooming.deep / 2.;
    assert_eq!((height(&w, 0), height(&w, 1)), (half, half));
    Ok(())
}
#[test]
fn a_removed_selection_comes_back() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.zooming.toggle.choices.collapse = true;
    select(&mut w, 0..=0);
    let own = w.studio.span.clone();
    w.studio.toggle_zoom();
    assert_eq!(
        w.studio.span.as_ref().map(tools::Span::range),
        Some(12_000..12_000)
    );
    w.studio.toggle_zoom();
    assert_eq!(w.studio.span, own);
    // Not over one that was made since.
    w.studio.toggle_zoom();
    let other = Some(tools::Span::over(0..=0, &(30_000..31_000)));
    w.studio.span = other.clone();
    w.studio.toggle_zoom();
    assert_eq!(w.studio.span, other);
    Ok(())
}
#[test]
fn another_session_keeps_the_choices_and_the_usual_grid() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.zooming.toggle.choices.high = High::Fixed("Large", 193.);
    select(&mut w, 0..=0);
    w.studio.toggle_zoom();
    assert_eq!(height(&w, 0), 193.);
    w.studio.grid = Grid::Eighth;
    let path = w.studio.path.clone();
    w.studio.run(Action::Open(path))?;
    assert!(!w.studio.zooming.toggle.on());
    assert_eq!(height(&w, 0), tracks::MEDIUM);
    assert_eq!(w.studio.grid, Grid::Slip);
    assert_eq!(
        w.studio.zooming.toggle.choices.high,
        High::Fixed("Large", 193.)
    );
    Ok(())
}
#[test]
fn preferences_take_effect_with_ok_only() {
    let ctx = egui::Context::default();
    let (mut draft, mut midi) = (Choices::default(), Default::default());
    let mut answers = Vec::new();
    // The window ends 34 points below the row of the buttons.
    for left in [416., 502.] {
        for (n, pressed) in [None, Some(true), Some(false)].into_iter().enumerate() {
            let pos = pos2(left, SIZE.y - 23.);
            let mut events = vec![Event::PointerMoved(pos)];
            events.extend(pressed.map(|pressed| Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            }));
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, SIZE)),
                time: Some(f64::from(left) + n as f64 * 0.1),
                events,
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                let panel = egui::CentralPanel::default().frame(egui::Frame::NONE);
                panel.show(ctx, |ui| {
                    answers.extend(preferences_face(ui, &mut draft, &mut midi))
                });
            });
        }
    }
    assert_eq!(answers, [false, true]);
}
#[test]
fn a_track_that_fills_the_window_starts_at_its_top() -> Result<()> {
    let mut w = Window::new()?;
    select(&mut w, 1..=1);
    w.studio.toggle_zoom();
    for _ in 0..8 {
        w.frame(vec![]);
    }
    // The first track is one usual height above it.
    let seen = w.studio.universe.top();
    assert!((seen - tracks::MEDIUM).abs() < 0.5, "{seen}");
    Ok(())
}
#[test]
fn a_click_in_an_empty_lane_is_a_place_to_zoom_to() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.toggle_zoom();
    assert!(!w.studio.zooming.toggle.on());
    // This is what such a click leaves.
    (w.studio.selection, w.studio.span) = (None, None);
    w.studio.paste_target = Some(1);
    w.studio.toggle_zoom();
    let high = w.studio.zooming.deep;
    assert_eq!((height(&w, 0), height(&w, 1)), (tracks::MEDIUM, high));
    w.studio.paste_target = Some(0);
    w.frame(vec![]);
    assert_eq!((height(&w, 0), height(&w, 1)), (high, tracks::MEDIUM));
    Ok(())
}
#[test]
fn all_that_a_group_selects_shares_the_window() -> Result<()> {
    let mut w = Window::new()?;
    let mut group = brotools_engine::Group::new(1, "Both");
    (group.edit, group.edit_on) = (true, true);
    w.studio.arrange("", |d| {
        d.put_group(group, &BTreeSet::from([0, 1]), None, true)
    })?;
    w.studio.pick_clip(0, 0);
    w.studio.toggle_zoom();
    let half = w.studio.zooming.deep / 2.;
    assert_eq!((height(&w, 0), height(&w, 1)), (half, half));
    // Both are in view, from the top.
    for _ in 0..8 {
        w.frame(vec![]);
    }
    assert!(w.studio.universe.top().abs() < 0.5);
    Ok(())
}
#[test]
fn heights_stay_with_their_tracks_through_edits_and_undo() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.heights.insert(1, 43.);
    select(&mut w, 1..=1);
    w.studio.toggle_zoom();
    let high = w.studio.zooming.deep;
    w.studio.rework("Deleted", |d, _, _| {
        d.delete_tracks(&BTreeSet::from([0]), false)?;
        Ok(BTreeSet::new())
    })?;
    assert_eq!(w.studio.doc.as_ref().map(|d| d.tracks.len()), Some(1));
    assert_eq!(height(&w, 0), high);
    w.studio.action(Action::Undo(false));
    assert_eq!((height(&w, 0), height(&w, 1)), (tracks::MEDIUM, high));
    w.studio.toggle_zoom();
    assert_eq!((height(&w, 0), height(&w, 1)), (tracks::MEDIUM, 43.));
    Ok(())
}
#[test]
fn only_a_new_selection_keeps_the_old_one_away() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.zooming.toggle.choices.collapse = true;
    select(&mut w, 0..=0);
    w.studio.cursor = 40_000;
    let own = w.studio.span.clone();
    // The cursor goes to the start, and there again on the way back.
    w.studio.toggle_zoom();
    assert_eq!(w.studio.cursor, 12_000);
    // Pausing takes the insertion point along.
    w.studio.cursor = 20_000;
    w.studio.settle_point();
    w.frame(vec![]);
    w.studio.toggle_zoom();
    assert_eq!((w.studio.span.clone(), w.studio.cursor), (own, 12_000));
    // Away and back to the same place is a choice of its own.
    w.studio.toggle_zoom();
    let point = tools::Span::over(0..=0, &(12_000..12_000));
    w.studio.mark(tools::Span::over(1..=1, &(12_000..12_000)))?;
    w.studio.mark(point.clone())?;
    w.studio.toggle_zoom();
    assert_eq!(w.studio.span, Some(point));
    Ok(())
}
#[test]
fn the_grid_goes_back_as_it_came() -> Result<()> {
    for own in [true, false] {
        let mut w = Window::new()?;
        w.studio.zooming.toggle.choices.own_grid = own;
        w.studio.grid = Grid::Quarter;
        select(&mut w, 0..=0);
        w.studio.toggle_zoom();
        w.studio.grid = Grid::Sixteenth;
        // The choice counts from the next time on.
        w.studio.zooming.toggle.choices.own_grid = !own;
        w.studio.toggle_zoom();
        let grid = if own { Grid::Quarter } else { Grid::Sixteenth };
        assert_eq!(w.studio.grid, grid);
    }
    Ok(())
}
#[test]
fn the_stored_state_can_be_cleared_from_outside() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.zooming.toggle.choices.high = High::LastUsed;
    select(&mut w, 0..=0);
    w.studio.toggle_zoom();
    w.studio.heights.insert(0, 193.);
    w.studio.toggle_zoom();
    w.studio.toggle_out(false);
    w.studio.toggle_zoom();
    assert_eq!(height(&w, 0), tracks::MEDIUM);
    Ok(())
}
#[test]
fn tracks_without_audio_and_those_between_count_as_well() -> Result<()> {
    let mut w = Window::new()?;
    // A track without audio between the two others.
    w.studio.rework("", |d, _, _| {
        let at = d.add_vca("VCA 1", 9)?;
        d.move_tracks(&BTreeSet::from([at]), 1, None)?;
        Ok(BTreeSet::new())
    })?;
    let vca = |w: &Window, t: usize| {
        w.studio.doc.as_ref().unwrap().tracks[t].kind() == brotools_engine::Kind::Vca
    };
    assert!(vca(&w, 1) && !vca(&w, 2));
    let deep = w.studio.zooming.deep;
    select(&mut w, 0..=1);
    w.studio.toggle_zoom();
    assert_eq!((height(&w, 0), height(&w, 1)), (deep / 2., deep / 2.));
    assert_eq!(height(&w, 2), tracks::MEDIUM);
    w.studio.toggle_zoom();
    select(&mut w, 1..=1);
    w.studio.toggle_zoom();
    assert_eq!(height(&w, 1), deep);
    w.studio.toggle_zoom();
    // One between two of a group keeps its height and its room.
    let mut group = brotools_engine::Group::new(1, "Both");
    (group.edit, group.edit_on) = (true, true);
    w.studio.arrange("", |d| {
        d.put_group(group, &BTreeSet::from([0, 2]), None, true)
    })?;
    select(&mut w, 0..=0);
    w.studio.toggle_zoom();
    let high = (deep - tracks::MEDIUM) / 2.;
    let all = [0, 1, 2].map(|t| height(&w, t));
    assert_eq!(all, [high, tracks::MEDIUM, high]);
    Ok(())
}
#[test]
fn the_midi_page_takes_effect_with_ok_only() {
    let mut studio = Studio::default();
    let ctx = egui::Context::default();
    let mut time = 0.;
    // Returns where this word is shown.
    let mut frame = |studio: &mut Studio, word: &str, events: Vec<Event>| {
        time += 0.05;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(1200., 900.))),
            time: Some(time),
            events,
            ..Default::default()
        };
        let out = ctx.run(input, |ctx| {
            studio.preferences_window(ctx);
        });
        out.shapes.iter().find_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.text() == word => Some(t.pos + t.galley.size() / 2.),
            _ => None,
        })
    };
    let mut click = |studio: &mut Studio, word: &str| {
        for _ in 0..3 {
            frame(studio, word, vec![]);
        }
        let pos = frame(studio, word, vec![]).unwrap_or_else(|| panic!("no {word}"));
        frame(studio, word, vec![Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            let button = Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            frame(studio, word, vec![button]);
        }
    };
    let option = "MIDI Input Monitoring Follows Selected Track";
    assert!(!studio.inputs.follow);
    for (answer, after) in [
        ("Cancel", false),
        ("OK", true),
        ("Cancel", true),
        ("OK", false),
    ] {
        studio.zooming.toggle.draft = Some(Choices::default());
        click(&mut studio, "MIDI");
        assert!(studio.inputs.page.is_some_and(|p| p.open));
        let before = studio.inputs.follow;
        click(&mut studio, option);
        assert_eq!(studio.inputs.page.map(|p| p.follow), Some(!before));
        // Nothing has changed yet.
        assert_eq!(studio.inputs.follow, before);
        // The other page keeps it.
        click(&mut studio, "Editing");
        assert_eq!(
            studio.inputs.page.map(|p| (p.open, p.follow)),
            Some((false, !before))
        );
        click(&mut studio, answer);
        assert_eq!(studio.inputs.follow, after);
        assert!(studio.inputs.page.is_none() && studio.zooming.toggle.draft.is_none());
    }
}
