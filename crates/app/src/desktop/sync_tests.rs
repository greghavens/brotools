use super::*;
use crate::desktop::hear::tests::Room;

/// The made-up code of a machine that runs since then, up to so many quarters.
fn stream(rate: Rate, first: u64, since: Instant, quarters: std::ops::Range<u32>) -> Vec<Message> {
    let (kind, by) = kind(rate);
    let each = f64::from(by) / f64::from(rate.count()) / 4.;
    let one = |n: u32| {
        let at = since + Duration::from_secs_f64(f64::from(n) * each);
        let frame = first + u64::from(n / 8 * 2);
        let message = quarter(labelled(rate, frame * u64::from(by)), kind, (n % 8) as u8);
        (at, message.to_vec())
    };
    quarters.map(one).collect()
}
#[test]
fn playback_follows_a_code_from_its_place_until_it_stops() -> Result<()> {
    let mut room = Room::new()?;
    let ctx = egui::Context::default();
    let rate = Rate::ALL[2].0;
    let hour = rate.frame([1, 0, 0, 0]).unwrap();
    let doc = room.studio.doc.as_mut().unwrap();
    let hz = doc.sample_rate;
    doc.timecode = Timecode { rate, start: hour };
    room.studio.sync.setup.reader = "Made up".into();
    room.studio.turn_online();
    // Two whole places, the last of them told right now, and 100 ms into the session.
    let since = Instant::now() - Duration::from_millis(150);
    let all = stream(rate, hour + 2, since, 0..16);
    room.studio.sync.fake = all.clone();
    room.studio.poll_sync(&ctx, true);
    assert!(room.studio.follows_code(), "{}", room.studio.status);
    let place = room.studio.cursor as f64 / f64::from(hz);
    // It is made ready a quarter of a second ahead: 80 + 150 + 250 ms.
    assert!((0.47..0.6).contains(&place), "{place}");
    assert!(room.studio.playback.is_some());
    room.stall(1);
    let play = room.studio.playback.as_ref().unwrap();
    let heard = play.ctrl.heard_at(Instant::now(), hz).unwrap();
    let code = room.studio.sync.chase.as_ref().unwrap();
    let wanted = room
        .studio
        .online_place(code.now(Instant::now(), hz))
        .unwrap();
    assert!(
        (heard - wanted).abs() < f64::from(hz) / 100.,
        "{heard} {wanted}"
    );

    // What is generated from there reads the same again.
    let (mut clock, mut reader, mut told) = (Generator::default(), Reader::default(), vec![]);
    let start = Instant::now();
    let origin = rate.sample_of(hour, hz) as f64;
    for n in 0..400u32 {
        let after = Duration::from_millis(n.into());
        let place = origin + after.as_secs_f64() * f64::from(hz);
        clock.go(start + after, place, rate, hz, |m| {
            told.extend(reader.read(m))
        });
    }
    let Heard::Still(first) = told[0] else {
        panic!("{told:?}")
    };
    assert_eq!(first.label, [1, 0, 0, 0]);
    let whole = told.iter().filter_map(|h| match h {
        Heard::Quarter(own) => *own,
        _ => None,
    });
    let whole = whole.map(|c| c.label[3]).collect::<Vec<_>>();
    assert_eq!(whole, [2, 4, 6, 8]);

    // Without any more of it playback goes on for eight frames, and ends then.
    let late = Instant::now() - Duration::from_millis(500);
    let chase = room.studio.sync.chase.as_mut().unwrap();
    chase.at = late;
    room.studio.poll_sync(&ctx, true);
    assert!(room.studio.playback.is_none() && room.studio.sync.online);
    Ok(())
}

/// The code of a machine comes in on input 4, and what the machine plays on input 1.
#[test]
fn a_take_begins_at_the_insertion_to_the_sample_by_linear_timecode() -> Result<()> {
    const HZ: u32 = 48_000;
    let mut room = Room::new()?;
    let ctx = egui::Context::default();
    let rate = Rate::ALL.into_iter().find(|r| r.0.drops()).unwrap().0;
    let start = rate.frame([1, 0, 0, 0]).unwrap();
    let code = Timecode { rate, start };
    room.studio.doc.as_mut().unwrap().timecode = code;
    let setup = &mut room.studio.sync.setup;
    (setup.ltc_in, setup.ltc_out, setup.generates_ltc) = (Some(3), Some(1), true);
    room.studio.preferences.insertion = true;
    room.press(1, crate::desktop::arm::Press::Record);
    room.studio.cursor = 60_000;
    room.studio.turn_online();
    room.studio.tape.ready = true;
    // No two places close to each other sound alike.
    let sound = |at: u64| ((at * 7_919) % 30_011) as f32 / 60_022.;
    let mut machine = crate::ltc::Coder::new(0, code, HZ, 0);
    let mut reader = brotools_surface::ltc::Reader::new(HZ);
    let (began, mut told) = (Instant::now(), vec![]);
    for block in 0..700u64 {
        let first = block * 256;
        let at = began + Duration::from_secs_f64(first as f64 / f64::from(HZ));
        std::thread::sleep(at.saturating_duration_since(Instant::now()));
        let frames = (first..first + 256).flat_map(|n| {
            // It is switched off after two seconds and a half.
            let level = if n < 120_000 { machine.level(n) } else { 0. };
            [sound(n), 0., 0., level]
        });
        let out = room.block_at(at, &frames.collect::<Vec<_>>());
        for (n, x) in (first..).zip(out.iter().skip(1).step_by(2)) {
            told.extend(reader.push(*x).map(|w| (n, w)));
        }
        room.studio.poll_playback(&ctx);
        room.studio.poll_sync(&ctx, true);
    }
    assert!(room.studio.tape.live.is_none(), "{}", room.studio.status);
    assert!(room.studio.sync.online, "{}", room.studio.sync.trouble);
    // Each frame that goes out is heard as the same one of the machine ends there.
    assert!(told.len() > 20, "{told:?}");
    for (_, word) in &told {
        let place = placed(rate, &word.code, HZ).unwrap() - code.origin(HZ) as f64;
        let heard = word.end + 240.;
        assert!((place - heard).abs() < 1.5, "{place} {heard}");
    }
    // A machine that says the same over and over does not run.
    let (mut chase, each) = (None, Duration::from_secs_f64(1_601.6 / f64::from(HZ)));
    (0..9).for_each(|n| Chase::hear(&mut chase, 9., began + each * n, (rate, HZ), true));
    assert_eq!(chase.map(|c| c.good), Some(1));
    // What the machine played at each place lies there.
    let doc = room.studio.doc.as_ref().unwrap();
    let clip = doc.tracks[1].clips.last().unwrap();
    assert!(
        clip.start == 60_000 && clip.frames > 70_000,
        "{} {}",
        clip.start,
        clip.frames
    );
    let path = room.studio.path.parent().unwrap().join(&clip.media);
    let file = hound::WavReader::open(path)?;
    let all = file.into_samples::<f32>().skip(clip.offset as usize);
    for (n, x) in (60_000..61_000).zip(all) {
        let (got, wanted) = (x?, sound(n));
        assert!((got - wanted).abs() < 0.001, "{n}: {got} {wanted}");
    }
    Ok(())
}

/// A machine in the place of a real one: it does what it is told, and its code comes back.
#[test]
fn a_machine_does_what_the_transport_says_and_the_session_follows_it() -> Result<()> {
    let mut room = Room::new()?;
    let ctx = egui::Context::default();
    let rate = Rate::ALL[1].0;
    let hour = rate.frame([1, 0, 0, 0]).unwrap();
    let code = Timecode { rate, start: hour };
    let doc = room.studio.doc.as_mut().unwrap();
    doc.timecode = code;
    let hz = doc.sample_rate;
    let (say, said) = sync_channel(64);
    let sync = &mut room.studio.sync;
    (sync.setup.reader, sync.setup.master_port) = ("Made up".into(), "Made up".into());
    (sync.setup.master, sync.setup.preroll) = (true, 12);
    sync.worker = Some(Worker {
        heard: sync_channel(1).1,
        say,
        board: Default::default(),
        stop: Default::default(),
    });
    let told = || {
        let all = said.try_iter().filter_map(|s| match s {
            Say::Machine(message) => Reader::default().read(&message),
            Say::Code(_) => None,
        });
        let all = all.map(|h| match h {
            Heard::Machine(ALL, what) => what,
            other => panic!("{other:?}"),
        });
        all.collect::<Vec<_>>()
    };
    let at = |frames: u64| Machine::Locate(rate.label(hour + frames));
    let count = u64::from(rate.count());
    let second = u64::from(hz);

    // It rolls from ahead of the place, and records once its code is there.
    room.studio.drive_machine(true);
    room.studio.turn_online();
    room.studio.action(Action::Seek(second));
    assert_eq!(told(), [at(count)]);
    room.studio.press_record()?;
    room.studio.action(Action::Play);
    assert_eq!(told(), [at(count - 12), Machine::Deferred]);
    assert!(room.studio.playback.is_none() && !room.studio.tape.ready);
    let began = Instant::now();
    let all = stream(rate, hour + count - 12, began, 0..400);
    let mut sent = 0;
    while told().is_empty() {
        assert!(began.elapsed() < Duration::from_secs(2), "no Record");
        room.stall(1);
        let now = Instant::now();
        let new = all[sent..].iter().take_while(|m| m.0 <= now).cloned();
        room.studio.sync.fake = new.collect();
        sent += room.studio.sync.fake.len();
        room.studio.poll_sync(&ctx, true);
    }
    let late = began.elapsed().as_secs_f64() - 12. / count as f64;
    assert!((0. ..0.25).contains(&late), "{late}");
    assert!(room.studio.follows_code() && room.studio.sync.reel.records);

    // The session ends because the machine does.
    room.studio.action(Action::Stop);
    assert_eq!(told(), [Machine::RecordEnd, Machine::Stop]);
    assert!(room.studio.playback.is_some());
    room.studio.sync.chase.as_mut().unwrap().at = began;
    room.studio.poll_sync(&ctx, true);
    assert!(room.studio.playback.is_none() && room.studio.sync.online);

    // By itself the session waits for the machine in silence.
    room.studio.drive_machine(false);
    room.studio.turn_online();
    room.studio.action(Action::Seek(second / 2));
    room.studio.poll_sync(&ctx, true);
    assert_eq!(told(), [at(count / 2 - 12)]);
    room.studio.action(Action::Play);
    room.stall(1);
    room.studio.poll_sync(&ctx, true);
    assert_eq!(told(), [at(count / 2 - 12), Machine::Deferred]);
    let ctrl = &room.studio.playback.as_ref().unwrap().ctrl;
    let heard = ctrl.heard_at(Instant::now(), hz).unwrap();
    let waits = (second / 2) as f64 - heard;
    assert!((0.4..0.6).contains(&(waits / f64::from(hz))), "{waits}");
    room.studio.action(Action::Stop);
    told();

    // Nothing goes out while it is off.
    room.studio.sync.setup.master = false;
    room.studio.action(Action::Seek(0));
    room.studio.poll_sync(&ctx, true);
    assert_eq!(told(), []);
    Ok(())
}
