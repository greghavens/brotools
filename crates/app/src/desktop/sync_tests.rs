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
