//! A script and a window, with the socket between them.
use super::*;
use std::sync::mpsc::channel;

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
