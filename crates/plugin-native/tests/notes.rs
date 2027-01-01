//! Instruments of others, in all formats that run here: their notes come at the very sample,
//! from the track and from a keyboard, and none of them stays.
use brotools_engine::{
    MediaPool, Session,
    midi::{Event, MidiTrack},
    plugins::{Foreign, Insert},
};
use brotools_hosting::{
    Helper, Hosting, LEAD, Plugs, Result,
    scan::{Scan, Which},
    wire::BLOCK,
};
use std::{path::Path, process::Command, sync::Arc, time::Duration};
#[path = "tells/mod.rs"]
mod tells;

const HELPER: &str = env!("CARGO_BIN_EXE_brotools-plugin-helper");
const SOFT: &str = r#"
@prefix lv2: <http://lv2plug.in/ns/lv2core#> .
@prefix atom: <http://lv2plug.in/ns/ext/atom#> .
@prefix midi: <http://lv2plug.in/ns/ext/midi#> .
@prefix doap: <http://usefulinc.com/ns/doap#> .
<http://example.org/soft> a lv2:Plugin, lv2:InstrumentPlugin ; lv2:binary <LIBRARY> ;
    doap:name "Soft" ;
    lv2:port [ a lv2:ControlPort, lv2:InputPort ; lv2:index 0 ; lv2:symbol "none" ],
        [ a lv2:OutputPort, lv2:AudioPort ; lv2:index 1 ; lv2:symbol "out" ] ,
        [ a lv2:InputPort , lv2:ControlPort ; lv2:index 2 ; lv2:symbol "level" ;
          lv2:default 1.0 ; lv2:minimum 0 ; lv2:maximum 4e0 ] ,
        [ a lv2:OutputPort, lv2:ControlPort ; lv2:index 3 ; lv2:symbol "late" ;
          lv2:portProperty lv2:reportsLatency ] ,
        [ a lv2:InputPort, atom:AtomPort ; lv2:index 4 ; lv2:symbol "events" ;
          atom:supports midi:MidiEvent ] ,
        [ a lv2:ControlPort, lv2:InputPort ; lv2:index 5 ; lv2:symbol "side" ] .
"#;
const LONG: usize = 60_000;
/// Frames of a callback.
const PART: usize = 256;
/// Frames of a tick.
const TICK: usize = 50;
/// The end of so many notes at once that they go with several blocks.
const MANY: usize = 800;

/// What the plug-in sounds like with these, from sample to sample.
fn levels(all: &[(usize, [u8; 3])], long: usize) -> Vec<f32> {
    let mut all = all.iter().peekable();
    let mut keys = tells::Keys::new();
    let next = |n| {
        while let Some(own) = all.next_if(|e| e.0 <= n) {
            keys.midi(own.1);
        }
        keys.level()
    };
    (0..long).map(next).collect()
}
fn is_near(x: [f32; 2], wanted: f32) -> bool {
    x.iter().all(|x| (x - wanted).abs() < 1e-6)
}

#[test]
fn instruments_of_others_sound_their_notes_to_the_sample() -> Result<()> {
    let target = tempfile::tempdir()?;
    // Beside the helper, where all but the examples is built already.
    let built = Path::new(HELPER).parent().ok_or("no folder")?;
    let mut cargo = Command::new(env!("CARGO"));
    cargo.args(["build", "--locked", "--offline"]);
    cargo.args(["-p", "brotools-plugin-native"]);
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
    let text = SOFT.replace("LIBRARY", &soft);
    std::fs::write(folder.join("Soft.lv2/manifest.ttl"), text)?;
    let mut helper = Helper::new(HELPER);
    helper.env = vec![("BROTOOLS_TEST_PLUGIN".into(), "plays,late".into())];
    let scan = Scan {
        helper: &helper,
        folders: &[folder],
        store: &target.path().join("list.json"),
        limit: Duration::from_secs(20),
    };
    let list = scan.run(Which::New, |_, _, _| true)?;

    // In ticks: the pedal goes by itself, two channels have the same key, and much more at
    // once than goes with one block.
    let mut score = vec![
        (0, [0xe0, 0, 80]),
        (10, [0x90, 60, 100]),
        (11, [0xb0, 64, 127]),
        (33, [0xb0, 74, 9]),
        (50, [0x93, 60, 7]),
        (77, [0x80, 60, 30]),
        (77, [0x90, 60, 1]),
        (90, [0xd0, 55, 0]),
        (101, [0xc0, 5, 0]),
        (120, [0xe0, 0, 100]),
        (200, [0x80, 60, 64]),
        (303, [0xb0, 64, 0]),
        (900, [0x83, 60, 64]),
    ];
    for channel in 0..2 {
        score.extend((0..100).map(|key| (600, [0x95 + channel, key, 90])));
        score.extend((0..100).map(|key| (MANY as u64, [0x85 + channel, key, 64])));
    }
    score.sort_by_key(|e| e.0);

    let wav = target.path().join("None.wav");
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: 48_000,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut file = hound::WavWriter::create(&wav, spec)?;
    (0..200).try_for_each(|_| file.write_sample(0f32))?;
    file.finalize()?;
    let path = target.path().join("Room.brotools");
    let mut doc = Session::stems(&path, &[wav]).map_err(|e| e.to_string())?;
    doc.minimum_frames = Some(LONG as u64);
    let mut midi = MidiTrack::empty(480, "Keys");
    let all = Arc::make_mut(&mut midi.events);
    let end = all.pop().ok_or("no end")?;
    all.extend(score.iter().map(|(tick, bytes)| {
        let count = if matches!(bytes[0] >> 4, 12 | 13) {
            1
        } else {
            2
        };
        Event {
            tick: *tick,
            status: bytes[0],
            meta: None,
            data: bytes[1..=count].to_vec(),
            was: None,
        }
    }));
    all.push(Event { tick: 1100, ..end });
    doc.tracks[0].midi = Some(midi);
    doc.tracks[0].clips.clear();

    for format in ["clap", "vst3", "lv2"] {
        let all = list.found().map(|f| f.0);
        let own = all.into_iter().find(|f| match format {
            "clap" => f.id == "org.brotools.test.gain",
            "vst3" => f.name == "Test Dim",
            _ => f.id == "http://example.org/soft",
        });
        let own = own.ok_or_else(|| format!("{format}: {:?}", list.entries))?;
        // The one for VST3 only has the first kind of list, which does not say so.
        assert!((own.instrument || format == "vst3") && own.not.is_none());
        doc.tracks[0].inserts = vec![Insert {
            foreign: Some(Foreign {
                format: format.into(),
                id: own.id.clone(),
                name: own.name.clone(),
                instrument: true,
                ..Foreign::default()
            }),
            ..Insert::default()
        }];
        // It has no programs.
        let score = score
            .iter()
            .filter(|e| format != "vst3" || e.1[0] >> 4 != 12);
        let score = score.map(|(tick, bytes)| (*tick as usize * TICK, *bytes));
        let score = score.collect::<Vec<_>>();
        let wanted = levels(&score, LONG);
        let hosts = Arc::new(Plugs::new(helper.clone(), list.clone()));
        let mut pool = MediaPool::default();
        pool.hosts = Some(hosts);
        let out = target.path().join(format!("{format}.wav"));
        let made = doc.bounce_file(&path, &mut pool, &out, None);
        made.map_err(|e| e.to_string())?;
        let all = hound::WavReader::open(&out)?.into_samples::<f32>();
        let all = all.collect::<std::result::Result<Vec<_>, _>>()?;
        assert!(all.len() >= LONG * 2);
        for (n, x) in all.as_chunks::<2>().0.iter().take(LONG).enumerate() {
            // So many come over a few blocks.
            let waits = [600, MANY]
                .iter()
                .any(|t| (t * TICK..t * TICK + 6 * BLOCK).contains(&n));
            assert!(
                waits || is_near(*x, wanted[n]),
                "{format} {n} {x:?} {}",
                wanted[n]
            );
        }

        let kept = doc.tracks[0].inserts[0].foreign.clone().ok_or("none")?;
        let name = list.place(&kept).ok_or("it is nowhere")?.name(&|| Ok(()))?;
        let hosting = Hosting::open_kept(helper.clone(), &name, 48_000, &kept)?;
        doc.tracks[0].inserts = vec![Insert {
            foreign: Some(kept),
            outside: hosting.insert().outside,
            ..Insert::default()
        }];
        // In the midst of held notes, of the pedal and of all else, and back again. What has
        // no place to rest, as a sound, stays until it is told of another.
        let mut player = doc.compile(&path, &mut pool).map_err(|e| e.to_string())?;
        player.play();
        for at in [150 * TICK, 1000 * TICK, 250 * TICK] {
            player.seek(at as u64);
            let late = player.latency();
            let good = [3, 12, 48].into_iter().any(|slow| {
                player.seek(at as u64);
                while !player.ready() {
                    std::thread::sleep(Duration::from_millis(5));
                }
                let mut all = vec![];
                for _ in 0..30 {
                    let mut part = [[0.; 2]; PART];
                    player.render(&mut part);
                    all.extend(part);
                    std::thread::sleep(Duration::from_micros(PART as u64 * slow * 1000 / 48));
                }
                let mut pairs = all[late..].iter().zip(&wanted[at..]).enumerate();
                let wrong = pairs.find(|(_, (x, w))| !is_near(**x, **w));
                wrong
                    .inspect(|w| eprintln!("{format} {at} {w:?}"))
                    .is_none()
            });
            assert!(good, "{format} {at}");
        }

        // From a keyboard, while nothing else plays. A busy computer can be late.
        let heard = [0].into_iter().collect();
        let bare = doc.stripped(&heard).0;
        let played = [
            (2, [0x90, 64, 101]),
            (3, [0xb0, 64, 127]),
            (5, [0x92, 64, 11]),
            (9, [0x80, 64, 3]),
            (20, [0xb0, 64, 0]),
            (21, [0x90, 70, 50]),
            (22, [0x92, 64, 0]),
        ];
        // The keyboard is gone at the end, and its note with that.
        let mut wanted = played.map(|(n, b)| (n * PART, b)).to_vec();
        wanted[6].1 = [0x82, 64, 64];
        wanted.push((30 * PART, [0x80, 70, 64]));
        let wanted = levels(&wanted, 60 * PART);
        let mut tries = [3, 12, 48].into_iter();
        loop {
            let slow = tries
                .next()
                .ok_or_else(|| format!("{format}: always late"))?;
            let strips = bare.live_strips(&path, &mut pool, &heard, PART);
            let mut strips = strips.map_err(|e| e.to_string())?;
            strips.start(|_| true);
            while !strips.ready() {
                std::thread::sleep(Duration::from_millis(5));
            }
            let late = strips.latency();
            assert!(late >= LEAD * BLOCK);
            let mut all = vec![];
            for n in 0..50 {
                for (_, bytes) in played.iter().filter(|p| p.0 == n) {
                    strips.play(0, 7, *bytes);
                }
                if n == 30 {
                    strips.leave(0, 7);
                }
                let (mut own, mut buses) = ([[0.; 2]; PART], [[0.; 2]; PART]);
                strips.render(
                    &mut own,
                    &mut buses,
                    None,
                    |_| true,
                    |_, _, x| x.fill([0.; 2]),
                );
                all.extend(own);
                std::thread::sleep(Duration::from_micros(PART as u64 * slow * 1000 / 48));
            }
            let mut pairs = all[late..].iter().zip(&wanted).enumerate();
            match pairs.find(|(_, (x, w))| !is_near(**x, **w)) {
                None => break,
                Some(wrong) => eprintln!("{format} {wrong:?}"),
            }
        }
    }
    Ok(())
}
