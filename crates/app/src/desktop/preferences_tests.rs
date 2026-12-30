use super::tools::tests::Window;
use super::*;
use serde_json::json;

fn draft(follows: bool) -> Draft {
    Draft {
        follows,
        winding: Default::default(),
        zoom: Choices::default(),
    }
}
#[test]
fn what_is_chosen_comes_back_and_leaves_the_rest_alone() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("new").join(FILE);
    let load = || {
        let mut read = (Preferences::default(), Choices::default());
        read.0.file = Some(file.clone());
        read.0.load(&mut read.1, &mut false);
        read
    };
    assert_eq!((load().0.follows, load().1), (false, Choices::default()));
    let mut studio = Studio::default();
    studio.preferences.file = Some(file.clone());
    studio.follow_playback(true);
    assert!(load().0.follows, "{}", studio.status);
    // A newer version may know more than this one.
    let mut all: Value = serde_json::from_slice(&std::fs::read(&file)?)?;
    all["operation"]["other"] = json!(7);
    all["later"] = json!([1]);
    std::fs::write(&file, all.to_string())?;
    let zoom = json!({
        "horizontal": "last used",
        "remove_range": true,
        "separate_grid": true,
        "follows_selection": true,
    });
    let mut choices = Choices::default();
    choices.read(&zoom);
    assert_ne!(choices, Choices::default());
    studio.keep_preference("editing", "zoom_toggle", choices.written());
    let (read, zoom) = load();
    assert!(read.follows && zoom == choices);
    let all: Value = serde_json::from_slice(&std::fs::read(&file)?)?;
    assert_eq!(
        (&all["operation"]["other"], &all["later"]),
        (&json!(7), &json!([1]))
    );
    // What is no preference stands for none.
    for text in [
        "",
        "no",
        "[]",
        r#"{"operation": 3, "editing": {"zoom_toggle": 1}}"#,
    ] {
        std::fs::write(&file, text)?;
        let (read, zoom) = load();
        assert!(!read.follows && zoom == Choices::default(), "{text}");
        studio.status.clear();
        studio.follow_playback(true);
        assert!(load().0.follows, "{text} {}", studio.status);
    }
    Ok(())
}
#[test]
fn midi_thru_stays_as_it_was_left() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let file = Some(dir.path().join(FILE));
    let load = |mut off: bool| {
        let mut read = Preferences {
            file: file.clone(),
            ..Default::default()
        };
        read.load(&mut Choices::default(), &mut off);
        off
    };
    assert!(!load(false) && load(true));
    let mut studio = Studio::default();
    studio.preferences.file = file.clone();
    for on in [false, true] {
        studio.choose_thru(on);
        assert!(studio.inputs.thru_off != on);
        assert!(load(false) != on && load(true) != on);
    }
    Ok(())
}
#[test]
fn the_winding_settings_are_kept_and_nonsense_is_not() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join(FILE);
    let load = || {
        let mut read = Preferences {
            file: Some(file.clone()),
            ..Default::default()
        };
        read.load(&mut Choices::default(), &mut false);
        (read.winding.latch, read.winding.speed)
    };
    assert_eq!(load(), (false, 1000));
    let mut studio = Studio::default();
    studio.preferences.file = Some(file.clone());
    studio.open_preferences();
    let (was, mut now) = studio.preferences.open.ok_or("not open")?;
    now.winding.latch = true;
    studio.take_preferences(was, now);
    // Only what was changed is written.
    let all: Value = serde_json::from_slice(&std::fs::read(&file)?)?;
    assert_eq!(all, json!({"operation": {"latch_forward_rewind": true}}));
    let was = now;
    now.winding.speed = 3200;
    studio.take_preferences(was, now);
    assert_eq!(load(), (true, 3200));
    assert_eq!(studio.preferences.winding, now.winding);
    for speed in [
        json!(99),
        json!(3201),
        json!(-5),
        json!("fast"),
        json!(1e30),
    ] {
        let all = json!({"operation": {"forward_rewind_percent": speed}});
        std::fs::write(&file, all.to_string())?;
        assert_eq!(load(), (false, 1000), "{speed}");
    }
    Ok(())
}
#[test]
fn two_windows_keep_what_the_other_has_changed() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join(FILE);
    std::fs::write(&file, r#"{"editing": {"zoom_toggle": {"later": 5}}}"#)?;
    let ctx = egui::Context::default();
    ctx.set_embed_viewports(true);
    let mut both = [Studio::default(), Studio::default()];
    for studio in &mut both {
        studio.preferences.file = Some(file.clone());
        studio.open_preferences();
    }
    let changes: [fn(&mut Choices); 2] =
        [|c| c.collapse = !c.collapse, |c| c.own_grid = !c.own_grid];
    for (studio, change) in both.iter_mut().zip(changes) {
        let (was, mut now) = studio.preferences.open.ok_or("not open")?;
        change(&mut now.zoom);
        studio.take_preferences(was, now);
    }
    let mut zoom = Choices::default();
    let mut read = Preferences {
        file: Some(file.clone()),
        ..Default::default()
    };
    read.load(&mut zoom, &mut false);
    let mut wanted = Choices::default();
    changes.iter().for_each(|change| change(&mut wanted));
    assert_eq!(zoom, wanted);
    let all: Value = serde_json::from_slice(&std::fs::read(&file)?)?;
    assert_eq!(all["editing"]["zoom_toggle"]["later"], 5);
    Ok(())
}
#[test]
fn a_preference_that_cannot_be_saved_still_counts_and_is_told() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut studio = Studio::default();
    // A folder is where the file should be.
    studio.preferences.file = Some(dir.path().to_owned());
    studio.follow_playback(true);
    assert!(studio.preferences.follows);
    assert!(studio.status.contains("not saved"), "{}", studio.status);
    Ok(())
}
#[test]
fn the_window_changes_what_was_changed_in_it() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut studio = Studio::default();
    studio.preferences.file = Some(dir.path().join(FILE));
    let ctx = egui::Context::default();
    // Seen as a window of its own in here.
    let at = |x: f32, y: f32| egui::pos2(x, y);
    let mut page = Page::Editing;
    let mut now = draft(false);
    let mut answers = vec![];
    // Operation, its box, Editing, OK.
    for pos in [
        at(124., 14.),
        at(22., 74.),
        at(202., 14.),
        at(502., SIZE.y - 23.),
    ] {
        for pressed in [true, false] {
            let input = egui::RawInput {
                events: vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: Default::default(),
                    },
                ],
                ..Default::default()
            };
            for input in [Default::default(), input] {
                let _ = ctx.run(input, |ctx| {
                    let panel = egui::CentralPanel::default().frame(egui::Frame::NONE);
                    panel.show(ctx, |ui| answers.extend(face(ui, &mut page, &mut now)));
                });
            }
        }
        if pos.y == 14. && pos.x < 200. {
            assert_eq!(page, Page::Operation);
        }
    }
    assert_eq!((now, page), (draft(true), Page::Editing));
    assert_eq!(answers, [true]);
    Ok(())
}
#[test]
fn the_letter_n_belongs_to_it_only_with_keyboard_focus() -> Result<()> {
    let mut w = Window::new()?;
    let press = |w: &mut Window| {
        for pressed in [true, false] {
            w.frame(vec![egui::Event::Key {
                key: egui::Key::N,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: Default::default(),
            }]);
        }
        w.studio.preferences.follows
    };
    assert!(!press(&mut w));
    w.studio.board.focus = focus::Focus::Commands;
    assert!(press(&mut w));
    assert!(!press(&mut w));
    Ok(())
}

#[test]
fn what_cannot_be_read_here_is_kept_to_the_letter() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("preferences.json");
    let odd = r#"[18446744073709551617, 1e999, {"a, \"}": 0.10000000000000000001}]"#;
    let text = format!(
        r#" {{"operation": {{"later": {odd}, "insertion_follows_playback": false}},
        "later": {odd}, "empty": {{}}, "midi": 7}} "#
    );
    std::fs::write(&file, text)?;
    let start = || {
        let mut own = Preferences {
            file: Some(file.clone()),
            ..Default::default()
        };
        let (mut zoom, mut thru_off) = Default::default();
        own.load(&mut zoom, &mut thru_off);
        (own, thru_off)
    };
    let (own, _) = start();
    own.save("operation", "insertion_follows_playback", true.into())?;
    own.save("midi", "thru", false.into())?;
    let kept = std::fs::read_to_string(&file)?;
    assert_eq!(kept.matches(odd).count(), 2, "{kept}");
    assert!(kept.contains(r#""empty": {}"#), "{kept}");
    let (own, thru_off) = start();
    assert!(own.follows && thru_off);
    // Nonsense counts as empty.
    for bad in [
        "",
        "{",
        "{}}",
        r#"{"a": 1,}"#,
        r#"{"a" 1}"#,
        r#"{,"a": 1}"#,
        "[1]",
    ] {
        std::fs::write(&file, bad)?;
        own.save("midi", "thru", true.into())?;
        let all: Value = serde_json::from_slice(&std::fs::read(&file)?)?;
        assert_eq!(all, json!({"midi": {"thru": true}}), "{bad}");
    }
    Ok(())
}
