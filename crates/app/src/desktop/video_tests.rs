use super::*;
use crate::desktop::tools::tests::Window;

fn atom(name: &[u8; 4], own: &[u8]) -> Vec<u8> {
    [&(own.len() as u32 + 8).to_be_bytes()[..], name, own].concat()
}
fn numbers(own: &[u32]) -> Vec<u8> {
    own.iter().flat_map(|n| n.to_be_bytes()).collect()
}
/// A movie of 25 pictures in a second with 4 × 2 pixels in one color each, and as much sound
/// that only rises.
fn movie(count: u32) -> Vec<u8> {
    timed_movie(count, &[count, 1])
}
fn timed_movie(count: u32, times: &[u32]) -> Vec<u8> {
    composed_movie(count, times, &[])
}
fn composed_movie(count: u32, times: &[u32], offsets: &[u32]) -> Vec<u8> {
    let pictures = (0..count).flat_map(|n| [n as u8, 10, 20].repeat(8));
    let sound = (0..count * 1_920).flat_map(|n| (n as i16).to_le_bytes());
    let data = pictures.chain(sound).collect::<Vec<_>>();
    let first = 16 + 8;
    let track = |kind: &[u8; 4], clock: u32, about: Vec<u8>, tables: Vec<u8>| {
        let head = numbers(&[0, 0, 0, clock, 0, 0]);
        let hdlr = [&numbers(&[0, 0])[..], kind, &[0; 13]].concat();
        let stsd = [numbers(&[0, 1]), numbers(&[about.len() as u32 + 4]), about].concat();
        let stbl = [atom(b"stsd", &stsd), tables].concat();
        let minf = atom(b"minf", &atom(b"stbl", &stbl));
        let all = [atom(b"mdhd", &head), atom(b"hdlr", &hdlr), minf].concat();
        atom(b"trak", &atom(b"mdia", &all))
    };
    let mut about = [&b"raw "[..], &[0; 82]].concat();
    (about[29], about[31], about[79]) = (4, 2, 24);
    let tables = [
        atom(
            b"stts",
            &numbers(&[&[0, times.len() as u32 / 2][..], times].concat()),
        ),
        atom(b"stsc", &numbers(&[0, 1, 1, count, 1])),
        atom(b"stsz", &numbers(&[0, 24, count])),
        atom(b"stco", &numbers(&[0, 1, first])),
    ];
    let mut video_tables = tables.concat();
    if !offsets.is_empty() {
        video_tables.extend(atom(
            b"ctts",
            &numbers(&[&[0, offsets.len() as u32 / 2][..], offsets].concat()),
        ));
    }
    let video = track(b"vide", 25, about, video_tables);
    let mut about = [&b"sowt"[..], &[0; 28]].concat();
    (about[21], about[23]) = (1, 16);
    about[28..30].copy_from_slice(&48_000u16.to_be_bytes());
    let moments = count * 1_920;
    let tables = [
        atom(b"stsc", &numbers(&[0, 1, 1, moments, 1])),
        atom(b"stsz", &numbers(&[0, 1, moments])),
        atom(b"stco", &numbers(&[0, 1, first + 24 * count])),
    ];
    let sound = track(b"soun", 48_000, about, tables.concat());
    let head = atom(b"ftyp", b"qt  \0\0\0\0");
    let all = atom(b"moov", &[video, sound].concat());
    [head, atom(b"mdat", &data), all].concat()
}
#[test]
fn a_movie_is_read_cut_and_shown_where_the_cursor_is() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("Scene.mov");
    std::fs::write(&path, movie(50))?;
    let own = movie::open(&path)?;
    assert_eq!((own.size, own.pace, own.count), ([4, 2], [25, 1], 50));
    let shown = Reader::new(own.clone(), Arc::default())?.picture(7)?;
    assert_eq!(
        (shown.size, &shown.pixels[..4]),
        ([4, 2], &[7, 10, 20, 255][..])
    );
    let wav = dir.path().join("Scene.wav");
    own.write_sound(48_000, std::fs::File::create(&wav)?, &Arc::default())?;
    let heard = hound::WavReader::open(&wav)?.into_samples::<i16>();
    assert_eq!(heard.map_while(|x| x.ok()).nth(30_000), Some(30_000));
    // A damaged one is refused by its name, and never more than that.
    let whole = std::fs::read(&path)?;
    for end in (0..whole.len()).step_by(97) {
        std::fs::write(&path, &whole[..end])?;
        let why = movie::open(&path).err().map(|e| e.to_string());
        assert!(why.is_some_and(|w| w.contains("Scene.mov")), "{end}");
    }
    std::fs::write(&path, &whole)?;

    let mut w = Window::new()?;
    w.studio.take_video(Box::new(own), Place::Start, false);
    assert_eq!(w.studio.end, 96_000);
    // 30 frames in the session, and 25 in the movie.
    assert!(w.studio.uneven_words().is_some());
    for cut in [
        Cut::Separate(48_000),
        Cut::Move(1, 60_000),
        Cut::Trim(0, true, 24_000),
    ] {
        w.studio.cut_video(cut);
    }
    let before = w.studio.doc.clone();
    w.studio.videos.universe = true;
    let _ = w
        .ctx
        .run(Default::default(), |ctx| w.studio.video_universe(ctx));
    w.studio.video_range(0, 0, true, true, false);
    let first_end = before.as_ref().unwrap().video.as_ref().unwrap().clips[0].end(48_000);
    assert!((w.studio.sight().visible() - first_end as f64).abs() < 1.);
    w.studio.video_range(1, 0, true, true, true);
    assert_eq!(w.studio.timeline_range(), Some(0..108_000));
    w.studio.video_range(1, 1, true, false, true);
    assert_eq!(w.studio.timeline_range(), Some(60_000..108_000));
    w.studio.video_range(1, 1, false, false, true);
    assert!(w.studio.timeline_range().is_none());
    assert_eq!(w.studio.insertion(), 60_000);
    assert_eq!(w.studio.doc, before);
    w.studio.videos.universe = false;
    let doc = w.studio.doc.clone().unwrap();
    let video = doc.video.as_ref().unwrap();
    let at = |sample| video.at(sample, 48_000).map(|s| s.1);
    // Until 24 000 as it was, then nothing, and what followed is a quarter later.
    assert_eq!(
        [at(1_920), at(30_000), at(60_000)],
        [Some(1), None, Some(25)]
    );
    let read = serde_json::from_str::<Session>(&serde_json::to_string(&doc)?)?;
    assert_eq!(read, doc);

    w.studio.action(Action::Seek(60_000 + 2 * 1_920));
    let since = Instant::now();
    loop {
        w.studio.follow_picture(&w.ctx);
        if let Some(shown) = &w.studio.videos.shown {
            assert_eq!(shown.which.1, 27);
            break;
        }
        assert!(since.elapsed() < Duration::from_secs(20));
        std::thread::sleep(Duration::from_millis(1));
    }
    w.frame(vec![]);
    w.studio.action(Action::Undo(false));
    assert_eq!(
        w.studio.doc.as_ref().unwrap().video.as_ref().unwrap().clips[0].count,
        25
    );
    Ok(())
}

#[test]
fn variable_frames_keep_their_presentation_times() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("Variable.mp4");
    for times in [&[1, 1, 1, 0, 2, 2][..], &[1, 1, 1, 2], &[1, 1, u32::MAX, 2]] {
        std::fs::write(&file, timed_movie(4, times))?;
        assert!(movie::open(&file).is_err());
    }
    let composed = |offsets: &[u32]| -> Result<_> {
        std::fs::write(&file, composed_movie(4, &[1, 1, 1, 3, 1, 2, 1, 1], offsets))?;
        movie::open(&file)
    };
    assert!(composed(&[2, 2, 1, 2]).is_err());
    assert!(composed(&[1, 1, 3, 0]).is_err()); // identical presentation timestamps
    let reordered = composed(&[1, 2, 3, 0])?;
    assert_eq!(
        reordered.timing.as_ref().unwrap().boundaries,
        [0, 1, 3, 5, 6]
    );
    let mut decode = Reader::new(reordered, Arc::default())?;
    for (n, red) in [(2, 2), (0, 1), (3, 3), (1, 0)] {
        assert_eq!(decode.picture(n)?.pixels[0], red);
    }
    // The last displayed picture is decoded earlier and has a longer duration.
    let reordered = composed(&[1, 0, 1, 6, 2, 0])?;
    assert_eq!(
        reordered.timing.as_ref().unwrap().boundaries,
        [0, 4, 6, 7, 10]
    );
    assert_eq!(
        Reader::new(reordered, Arc::default())?.picture(3)?.pixels[0],
        1
    );
    assert_eq!(
        composed(&[2, 2, 2, 3])?.timing.unwrap().boundaries,
        [0, 1, 5, 7, 8]
    );
    std::fs::write(
        &file,
        composed_movie(4, &[1, 1, 1, 3, 1, 2, 1, 1], &[2, 2, 2, 2]),
    )?;
    let own = movie::open(&file)?;
    let mut reader = Reader::new(own.clone(), Arc::default())?;
    let mut w = Window::new()?;
    w.studio.take_video(Box::new(own), Place::Start, false);
    let doc = w.studio.doc.as_ref().unwrap();
    let video = doc.video.as_ref().unwrap();
    for rate in [44_100, 48_000, 96_000, 44_101] {
        for (n, ticks) in [0u64, 1, 4, 6, 7].into_iter().enumerate() {
            let sample = (ticks * u64::from(rate)).div_ceil(25);
            if sample > 0 {
                assert_eq!(video.at(sample - 1, rate).unwrap().1, n as u64 - 1);
            }
            if n < 4 {
                let (_, frame, since) = video.at(sample, rate).unwrap();
                assert_eq!((frame, since), (n as u64, sample));
                assert_eq!(reader.picture(frame)?.pixels[0], n as u8);
            } else {
                assert_eq!(video.end(rate), sample);
                assert!(video.at(sample, rate).is_none());
            }
        }
    }
    w.studio.cut_video(Cut::Separate(8_000));
    w.studio.cut_video(Cut::Trim(0, false, 2_100));
    let doc = w.studio.doc.as_ref().unwrap();
    let again = serde_json::from_str::<Session>(&serde_json::to_string(doc)?)?;
    let video = again.video.unwrap();
    video.validate()?;
    assert_eq!(video.clips.len(), 2);
    assert_eq!((video.clips[0].first, video.clips[1].first), (1, 2));
    assert_eq!(video.at(7_679, 48_000), Some((0, 1, 1_920)));
    assert_eq!(video.at(7_680, 48_000), Some((1, 2, 7_680)));
    assert_eq!(video.at(11_520, 48_000), Some((1, 3, 11_520)));
    Ok(())
}

#[test]
fn movie_bounce_keeps_partial_frames_and_the_stereo_mix() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let source = dir.path().join("shots.mov");
    let output = dir.path().join("mix.mov");
    std::fs::write(&source, movie(50))?;
    let mut w = Window::new()?;
    w.studio
        .take_video(Box::new(movie::open(&source)?), Place::Start, false);
    let doc = w.studio.doc.as_mut().unwrap();
    let track = doc.video.as_mut().unwrap();
    let mut mask = track.clips[0].clone();
    mask.start = 3840;
    mask.count = 1;
    mask.muted = true;
    track.clips.push(mask);
    let mut run = |watch: &brotools_engine::Watch| {
        movie::bounce::write(
            doc,
            &w.studio.path,
            &mut w.studio.pool,
            &Default::default(),
            watch,
            &output,
            960..9600,
        )
    };
    let stop = brotools_engine::Watch::default();
    stop.cancel();
    assert!(run(&stop).is_err() && !output.exists());
    run(&Default::default())?;
    let original = std::fs::read(&output)?;
    assert!(run(&Default::default()).is_err());
    assert_eq!(std::fs::read(&output)?, original);
    assert_eq!(std::fs::read(&source)?, movie(50));
    let made = movie::open(&output)?;
    let timing = made.timing.as_ref().unwrap();
    assert_eq!(timing.clock, 48000);
    assert_eq!(timing.boundaries, [0, 960, 2880, 4800, 6720, 8640]);
    let wav = dir.path().join("sound.wav");
    made.write_sound(48000, std::fs::File::create(&wav)?, &Arc::default())?;
    let mut audio = hound::WavReader::open(wav)?;
    assert_eq!(
        (
            audio.spec().channels,
            audio.spec().bits_per_sample,
            audio.duration()
        ),
        (2, 24, 8640)
    );
    assert!(audio.samples::<i32>().nth(1000).unwrap()? > 10000);
    let mut reader = Reader::new(made, Arc::default())?;
    assert_eq!(&reader.picture(3)?.pixels[..4], &[3, 10, 20, 255]);
    assert_eq!(&reader.picture(2)?.pixels[..4], &[0, 0, 0, 255]);
    assert_eq!(&reader.picture(0)?.pixels[..4], &[0, 10, 20, 255]);
    Ok(())
}

#[test]
fn video_lanes_keep_independent_edits_and_one_main_picture() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut w = Window::new()?;
    let first = dir.path().join("A.mov");
    let second = dir.path().join("B.mov");
    std::fs::write(&first, movie(50))?;
    std::fs::write(&second, movie(20))?;
    w.studio
        .take_video(Box::new(movie::open(&first)?), Place::Start, false);
    fn tracks(w: &Window) -> &brotools_engine::video::Video {
        w.studio.doc.as_ref().unwrap().video.as_ref().unwrap()
    }
    assert!(serde_json::to_value(tracks(&w))?.get("others").is_none());
    w.studio.videos.destination = Destination::New;
    w.studio
        .take_video(Box::new(movie::open(&second)?), Place::Start, false);
    assert_eq!(w.studio.end, 96_000);
    assert_eq!(tracks(&w).end(48_000), 38_400);
    let frame = |w: &mut Window, events| {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(720., 400.))),
            events,
            ..Default::default()
        };
        let _ = w.ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let row = Rect::from_min_size(pos2(10., 10.), vec2(680., 2. * HIGH));
                w.studio.video_lane(
                    ui,
                    (row, 130.),
                    |at| 130. + at as f32 / 100.,
                    |x| ((x - 130.) * 100.) as u64,
                    None,
                );
            });
        });
    };
    frame(&mut w, vec![]);
    let pos = pos2(212., 10. + 1.5 * HIGH);
    frame(&mut w, vec![egui::Event::PointerMoved(pos)]);
    for pressed in [true, false] {
        frame(
            &mut w,
            vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            }],
        );
    }
    assert_eq!(w.studio.videos.lane, 1);
    assert_eq!(w.studio.videos.chosen, Some(0));
    for cut in [Cut::Mute(0), Cut::Move(0, 1920)] {
        w.studio.cut_video(Cut::Lane(1, Box::new(cut)));
    }
    assert!(tracks(&w).at(1920, 48000).is_some());
    w.studio.cut_video(Cut::Offline);
    assert!(tracks(&w).offline);
    let before = w.studio.doc.clone().unwrap();
    assert_eq!(
        serde_json::from_slice::<Session>(&serde_json::to_vec(&before)?)?,
        before
    );
    w.studio.cut_video(Cut::Main(1));
    assert!(!tracks(&w).offline);
    assert!(tracks(&w).lane(1).unwrap().offline);
    assert!(tracks(&w).at(1920, 48000).is_none());
    assert_eq!(tracks(&w).clips[0].start, 1920);
    assert!(tracks(&w).clips[0].muted);
    w.studio.action(Action::Undo(false));
    assert_eq!(w.studio.doc.as_ref(), Some(&before));
    // Like pressing Online, explicitly making a track main resumes video.
    for _ in 0..2 {
        w.studio.cut_video(Cut::Main(1));
        assert!(!tracks(&w).offline);
    }
    assert_eq!(tracks(&w).name, before.video.as_ref().unwrap().name);
    w.studio.videos.destination = Destination::Other(0);
    w.studio
        .take_video(Box::new(movie::open(&second)?), Place::Start, false);
    assert_eq!(tracks(&w).others[0].clips.len(), 2);
    w.studio.cut_video(Cut::Remove);
    assert_eq!(tracks(&w).clips.len(), 2);
    assert!(tracks(&w).others.is_empty());
    Ok(())
}
