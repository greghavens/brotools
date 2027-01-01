//! What plug-ins of others are told of the session, in all formats that run here.
use brotools_engine::{
    MediaPool, Session, Song, TakeSpan,
    midi::Event,
    plugins::{Foreign, Insert},
};
use brotools_hosting::{
    Helper, Plugs, Result,
    scan::{Scan, Which},
};
use std::{path::Path, process::Command, sync::Arc, time::Duration};

mod tells;
use tells::{Heard, SCALE, THINGS};

const HELPER: &str = env!("CARGO_BIN_EXE_brotools-plugin-helper");
const SOFT: &str = r#"
@prefix lv2: <http://lv2plug.in/ns/lv2core#> .
@prefix atom: <http://lv2plug.in/ns/ext/atom#> .
@prefix doap: <http://usefulinc.com/ns/doap#> .
<http://example.org/soft> a lv2:Plugin ; lv2:binary <LIBRARY> ; doap:name "Soft" ;
    lv2:port [ a lv2:AudioPort, lv2:InputPort ; lv2:index 0 ; lv2:symbol "in" ],
        [ a lv2:OutputPort, lv2:AudioPort ; lv2:index 1 ; lv2:symbol "out" ] ,
        [ a lv2:InputPort , lv2:ControlPort ; lv2:index 2 ; lv2:symbol "level" ;
          lv2:default 1.0 ; lv2:minimum 0 ; lv2:maximum 4e0 ] ,
        [ a lv2:OutputPort, lv2:ControlPort ; lv2:index 3 ; lv2:symbol "late" ;
          lv2:portProperty lv2:reportsLatency ] ,
        [ a lv2:InputPort, atom:AtomPort ; lv2:index 4 ; lv2:symbol "events" ;
          lv2:portProperty lv2:connectionOptional ;
          atom:supports <http://lv2plug.in/ns/ext/time#Position> ] .
"#;
const LENGTH: i64 = 160_000;
/// The tempo changes in the middle of a block.
const CHANGE: i64 = 50_000;
const TAKE: std::ops::Range<i64> = 47_003..55_010;
/// Seconds in a quarter note behind it, which MIDI has in whole microseconds.
const SLOW: f64 = 0.666_667;

/// The session is at 120 up to the tick 1000 of 480 in a quarter, and at 90 from there on.
/// From the second bar on there are three eighths in each.
fn wanted(frame: i64, cycle: Option<[f64; 2]>) -> Heard {
    let (quarter, tempo) = match frame < CHANGE {
        true => (frame as f64 / 24_000., 120.),
        false => {
            let past = (frame - CHANGE) as f64 / (48_000. * SLOW);
            (1000. / 480. + past, 60. / SLOW)
        }
    };
    let (bar, bars, meter) = match quarter < 4. {
        true => (0., 0, [4., 4.]),
        false => {
            let past = ((quarter - 4.) / 1.5 + 1e-7).floor();
            (4. + past * 1.5, 1 + past as i64, [3., 8.])
        }
    };
    Heard {
        frame,
        quarter,
        tempo,
        bar,
        bars,
        meter,
        plays: true,
        records: false,
        cycle,
    }
}
fn check(format: &str, frame: i64, heard: f32, cycle: Option<[f64; 2]>) {
    // LV2 has no word for a loop and a take.
    let cycle = cycle.filter(|_| format != "lv2");
    let records = cycle.is_some() && TAKE.contains(&frame);
    let wanted = Heard {
        records,
        ..wanted(frame, cycle)
    };
    let wanted = wanted.says(0);
    let heard = f64::from(heard) * SCALE;
    let what = frame.rem_euclid(THINGS);
    assert!(
        (heard - wanted).abs() < 5e-7 * wanted.abs().max(1.),
        "{format} {frame} ({what}): {heard} and not {wanted}"
    );
}

#[test]
fn plug_ins_of_every_format_hear_where_the_session_is() -> Result<()> {
    let target = tempfile::tempdir()?;
    // Beside the helper, where all but the examples is built already.
    let built = Path::new(HELPER).parent().ok_or("no folder")?;
    let mut cargo = Command::new(env!("CARGO"));
    cargo.args([
        "build",
        "--locked",
        "--offline",
        "-p",
        "brotools-plugin-native",
    ]);
    cargo.args(["--example", "gain", "--example", "dim", "--example", "soft"]);
    let root = built.parent().ok_or("no folder")?;
    assert!(cargo.arg("--target-dir").arg(root).status()?.success());
    let (first, last) = (std::env::consts::DLL_PREFIX, std::env::consts::DLL_SUFFIX);
    let folder = target.path().join("Plug-ins");
    let put = |name: &str, to: &str| -> Result<()> {
        let to = folder.join(to);
        std::fs::create_dir_all(to.parent().ok_or("no folder")?)?;
        let from = built.join("examples").join(format!("{first}{name}{last}"));
        std::fs::copy(from, to)?;
        Ok(())
    };
    put("gain", "Gain.clap")?;
    let dim = match std::env::consts::OS {
        "macos" => "Dim.vst3/Contents/MacOS/Dim",
        "windows" => "Dim.vst3/Contents/x86_64-win/Dim.vst3",
        _ => "Dim.vst3/Contents/x86_64-linux/Dim.so",
    };
    put("dim", dim)?;
    let soft = format!("{first}soft{last}");
    put("soft", &format!("Soft.lv2/{soft}"))?;
    std::fs::write(
        folder.join("Soft.lv2/manifest.ttl"),
        SOFT.replace("LIBRARY", &soft),
    )?;
    let mut helper = Helper::new(HELPER);
    helper.env = vec![("BROTOOLS_TEST_PLUGIN".into(), "tells".into())];
    let scan = Scan {
        helper: &helper,
        folders: &[folder],
        store: &target.path().join("list.json"),
        limit: Duration::from_secs(20),
    };
    let list = scan.run(Which::New, |_, _, _| true)?;
    let hosts = Arc::new(Plugs::new(helper, list.clone()));

    let wav = target.path().join("Silence.wav");
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: 48_000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut file = hound::WavWriter::create(&wav, spec)?;
    for _ in 0..LENGTH * 2 {
        file.write_sample(0i16)?;
    }
    file.finalize()?;
    let path = target.path().join("Room.brotools");
    let plain = Session::stems(&path, &[wav]).map_err(|e| e.to_string())?;
    let event = |tick, meta, data: &[u8]| Event {
        tick,
        status: 0xff,
        meta: Some(meta),
        data: data.to_vec(),
        was: None,
    };
    let song = Song {
        start: 0,
        ppq: 480,
        events: vec![
            event(0, 0x51, &500_000u32.to_be_bytes()[1..]),
            event(0, 0x58, &[4, 2, 24, 8]),
            event(1000, 0x51, &666_667u32.to_be_bytes()[1..]),
            event(1920, 0x58, &[3, 3, 24, 8]),
        ],
        spread: vec![],
        was: vec![],
    };
    for (format, id) in [
        ("clap", "org.brotools.test.gain"),
        ("vst3", ""),
        ("lv2", "http://example.org/soft"),
    ] {
        let all = list.found().map(|f| f.0.clone());
        let found = all.into_iter().find(|f| match format {
            "vst3" => f.name == "Test Dim",
            _ => f.id == id,
        });
        let found = found.ok_or(format!("{format}: {:?}", list.entries))?;
        let mut doc = plain.clone();
        doc.song = Some(Arc::new(song.clone()));
        doc.tracks[0].inserts = vec![Insert {
            foreign: Some(Foreign {
                format: format.into(),
                id: found.id,
                name: found.name,
                ..Foreign::default()
            }),
            ..Insert::default()
        }];
        let mut pool = MediaPool::default();
        pool.hosts = Some(hosts.clone());
        // All of it into a file, where each sample lies at its frame.
        let out = target.path().join(format!("{format}.wav"));
        let made = doc.bounce_file(&path, &mut pool, &out, None);
        made.map_err(|e| e.to_string())?;
        let all = hound::WavReader::open(&out)?.into_samples::<f32>();
        let all = all.collect::<std::result::Result<Vec<_>, _>>()?;
        for (frame, x) in (0..LENGTH).zip(all.as_chunks::<2>().0) {
            check(format, frame, x[0], None);
        }
        // Around a loop with the change in it, where they are heard late.
        let (from, to) = (45_001, 60_010);
        let player = doc.printer(&path, &mut pool);
        let mut player = player.map_err(|e| e.to_string())?;
        player
            .set_loop(Some(from as u64..to as u64))
            .map_err(|e| e.to_string())?;
        // A part of it is recorded, and begins and ends within a block.
        let records = Arc::new(TakeSpan::default());
        records.begin(TAKE.start as u64);
        records.end(TAKE.end as u64);
        player.record(&records);
        player.play();
        let late = player.latency();
        let mut all = vec![[0.; 2]; 40_000];
        for block in all.chunks_mut(333) {
            player.render(block);
        }
        let cycle = [from, to].map(|f| wanted(f, None).quarter);
        for (n, x) in all[late..].iter().enumerate() {
            check(format, from + n as i64 % (to - from), x[0], Some(cycle));
        }
    }
    Ok(())
}
