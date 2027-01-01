//! A script and a window, with the socket between them.
use super::*;
use std::sync::mpsc::channel;

#[test]
fn scripted_bus_bounce_uses_the_named_source() -> Result<()> {
    let mut w = tools::tests::Window::new()?;
    w.studio.rework("", |doc, _, _| {
        doc.tracks
            .push(brotools_engine::Track::auxiliary("Room".into()));
        doc.tracks[0].routing.sends.push(brotools_engine::Send {
            bus: "Room".into(),
            gain: 0.,
            ..Default::default()
        });
        Ok([0].into())
    })?;
    let dir = tempfile::tempdir()?;
    for name in ["Room", "Master"] {
        let path = dir.path().join(format!("{name}.wav"));
        let line = json!({"command":"bounce","file":path,"source":name,"start":500,"end":3500});
        w.studio.script(line.as_object().unwrap())?;
        let until = Instant::now() + Duration::from_secs(30);
        while w.studio.rendering() {
            assert!(Instant::now() < until);
            thread::sleep(Duration::from_millis(5));
            w.frame(vec![]);
        }
        let mut reader = hound::WavReader::open(&path)?;
        let loud = match reader.spec().sample_format {
            hound::SampleFormat::Int => reader
                .samples::<i32>()
                .any(|s| s.unwrap().unsigned_abs() > 10),
            hound::SampleFormat::Float => reader.samples::<f32>().any(|s| s.unwrap().abs() > 0.01),
        };
        assert_eq!(loud, name == "Master");
    }
    Ok(())
}
#[test]
fn script_exports_use_new_paths_and_exact_ranges() -> Result<()> {
    let mut w = tools::tests::Window::new()?;
    let dir = tempfile::tempdir()?;
    let wav = dir.path().join("Bar.wav");
    let ask = |s: &mut Studio, line: Value| s.script(line.as_object().unwrap());
    for bad in [
        json!({"command":"bounce","file":wav,"start":20}),
        json!({"command":"bounce","file":wav,"start":30,"end":20}),
        json!({"command":"bounce","file":wav,"source":"Missing"}),
    ] {
        assert!(ask(&mut w.studio, bad).is_err());
    }
    let range = json!({"command":"bounce","file":wav,"start":100,"end":2500,"source":"Master"});
    assert!(matches!(
        ask(&mut w.studio, range.clone())?,
        Made::Later(Wait::Bounce)
    ));
    let until = Instant::now() + Duration::from_secs(30);
    while w.studio.rendering() {
        assert!(Instant::now() < until);
        thread::sleep(Duration::from_millis(5));
        w.frame(vec![]);
    }
    assert_eq!(hound::WavReader::open(&wav)?.duration(), 2400);
    assert!(ask(&mut w.studio, range).is_err());
    ask(
        &mut w.studio,
        json!({"command":"new_track","name":"Keys","kind":"instrument"}),
    )?;
    let mid = dir.path().join("Keys.mid");
    let midi = json!({"command":"export_midi","file":mid});
    ask(&mut w.studio, midi.clone())?;
    let original = std::fs::read(&mid)?;
    assert!(original.starts_with(b"MThd"));
    assert!(ask(&mut w.studio, midi).is_err());
    assert_eq!(std::fs::read(&mid)?, original);
    Ok(())
}
#[test]
fn scripts_pause_and_exchange_only_saved_sessions() -> Result<()> {
    let mut room = hear::tests::Room::new()?;
    let ask = |studio: &mut Studio, line: Value| -> Result<Value> {
        match studio.script(line.as_object().unwrap())? {
            Made::Now(value) => Ok(value),
            _ => Err("unexpected pending script".into()),
        }
    };
    let path = room.studio.path.clone();
    let before = std::fs::read(&path)?;
    let open = json!({"command":"open","file":path});
    let close = json!({"command":"close"});
    let pause = json!({"command":"pause"});
    let play = json!({"command":"play"});
    assert_eq!(ask(&mut room.studio, pause.clone())?["state"], "stopped");
    ask(&mut room.studio, play.clone())?;
    room.step(3);
    assert!(ask(&mut room.studio, close.clone()).is_err());
    let first = ask(&mut room.studio, pause.clone())?;
    assert_eq!(first["state"], "paused");
    assert_eq!(ask(&mut room.studio, pause)?, first);
    assert_eq!(ask(&mut room.studio, play)?["state"], "playing");
    ask(&mut room.studio, json!({"command":"stop"}))?;
    assert!(
        ask(
            &mut room.studio,
            json!({"command":"open","file":"relative.brotools"})
        )
        .is_err()
    );
    assert_eq!(ask(&mut room.studio, close.clone())?["open"], false);
    assert!(room.studio.doc.is_none());
    assert_eq!(ask(&mut room.studio, open.clone())?["open"], true);
    let studio = &mut room.studio;
    ask(
        studio,
        json!({"command":"rename","track":1,"name":"Changed"}),
    )?;
    let dirty = studio.doc.clone();
    assert!(ask(studio, close).is_err());
    assert!(ask(studio, open).is_err());
    assert_eq!(studio.doc, dirty);
    assert_eq!(std::fs::read(&path)?, before);
    Ok(())
}
#[test]
fn a_script_works_on_the_session_as_the_window_does() -> Result<()> {
    let mut window = tools::tests::Window::new()?;
    let studio = &mut window.studio;
    let dir = tempfile::tempdir()?;
    let at = dir.path().join("own/script");
    studio.scripts.server = Some(Server::open(&at, || ())?);
    // Nobody else takes its place, and other users do not get to it.
    assert!(Server::open(&at, || ()).is_err());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let rights = |p: &std::path::Path| p.metadata().unwrap().permissions().mode() & 0o777;
        assert_eq!((rights(&at), rights(at.parent().unwrap())), (0o600, 0o700));
    }
    let ask = |studio: &mut Studio, lines: &[Value]| -> Vec<Value> {
        let lines = lines.iter().map(Value::to_string).collect::<Vec<_>>();
        let (send, heard) = channel();
        let at = at.clone();
        let script = thread::spawn(move || {
            let told = |answer: &str| send.send(answer.to_owned()).unwrap();
            // It ends with the first line that is refused.
            let _ = wire::talk(&at, lines.into_iter().map(Ok), told);
        });
        while !script.is_finished() {
            studio.answer_scripts();
            thread::sleep(Duration::from_millis(1));
        }
        script.join().unwrap();
        let all = heard.try_iter();
        all.map(|a| serde_json::from_str(&a).unwrap()).collect()
    };
    let original = studio.path.clone();
    let closed = ask(
        studio,
        &[json!({"command":"close"}), json!({"command":"session"})],
    );
    assert_eq!(closed.len(), 2, "{closed:?}");
    assert_eq!(closed[1]["result"]["open"], false);
    let reopened = ask(studio, &[json!({"command":"open","file":original})]);
    assert_eq!(reopened[0]["result"]["open"], true, "{reopened:?}");
    let before = studio.doc.clone().unwrap();
    let made = ask(
        studio,
        &[
            json!({"id": 1, "command": "rename", "track": 1, "name": "Drums"}),
            json!({"id": "two", "command": "volume", "track": "Drums", "db": -6}),
            json!({"command": "mute", "track": 2, "on": true}),
            json!({"command": "solo", "track": 2, "on": true}),
            json!({"command": "new_track", "name": "Keys", "kind": "instrument"}),
            json!({"command": "add_location", "at": 100, "name": "Verse"}),
            json!({"command": "select", "start": 10, "end": 200, "tracks": [1, 2]}),
            json!({"command": "tracks"}),
        ],
    );
    assert_eq!(made.len(), 8, "{made:?}");
    assert!(made.iter().all(|a| a["ok"] == true), "{made:?}");
    assert_eq!((&made[0]["id"], &made[1]["id"]), (&json!(1), &json!("two")));
    assert_eq!(
        made[6]["result"],
        json!({"start": 10, "end": 200, "tracks": [1, 2]})
    );
    // A new track goes behind the one that was renamed.
    let tracks = &made[7]["result"];
    assert_eq!(
        (&tracks[0]["name"], &tracks[0]["db"]),
        (&json!("Drums"), &json!(-6.))
    );
    assert_eq!(
        (&tracks[2]["mute"], &tracks[2]["solo"]),
        (&json!(true), &json!(true))
    );
    assert!(
        studio
            .doc
            .as_ref()
            .unwrap()
            .tracks
            .iter()
            .any(|t| t.name == "Keys")
    );
    // Each was a step of its own, and a solo is none.
    let undo = json!({"command": "undo"});
    let made = ask(studio, &vec![undo; 6]);
    assert!(
        made[..5].iter().all(|a| a["ok"] == true) && made[5]["ok"] == false,
        "{made:?}"
    );
    assert_eq!(studio.doc.as_ref(), Some(&before));
    // What the window refuses comes back as it says it, and with a dialog open nothing
    // is changed.
    let made = ask(studio, &[json!({"command": "locate", "at": u64::MAX})]);
    assert!(
        made[0]["error"].as_str().unwrap().contains("ends at"),
        "{made:?}"
    );
    studio.new_tracks();
    let made = ask(
        studio,
        &[json!({"command": "session"}), json!({"command": "play"})],
    );
    assert_eq!(
        (&made[0]["ok"], &made[1]["error"]),
        (&json!(true), &json!(BUSY))
    );
    // A line that is too long or speaks another version is turned away.
    let long = json!({"command": "x".repeat(70_000)});
    for line in [long, json!({"version": 2, "command": "session"})] {
        assert_eq!(ask(studio, &[line])[0]["ok"], false);
    }
    studio.scripts = Scripts::default();
    assert!(!at.exists());
    Ok(())
}
