//! Other settings for plug-ins of others while they play, in all formats that run here.
use brotools_engine::{
    Session,
    plugins::{Foreign, Hosts, Insert, Place, Use},
};
use brotools_hosting::{
    Helper, Plugs, Result,
    scan::{Scan, Which},
    wire::BLOCK,
};
use std::{
    path::Path,
    process::Command,
    sync::Arc,
    time::{Duration, Instant},
};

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
        [ a lv2:InputPort, atom:AtomPort ; lv2:index 4 ; lv2:symbol "events" ] ,
        [ a lv2:AudioPort, lv2:InputPort ; lv2:index 5 ; lv2:symbol "side" ; lv2:name "Side" ;
          lv2:portProperty lv2:isSideChain ] .
"#;
/// None of them stops for that, and no block is without them.
#[test]
fn settings_are_laid_while_it_plays() -> Result<()> {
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
    helper.env = vec![("BROTOOLS_TEST_PLUGIN".into(), "programs".into())];
    let scan = Scan {
        helper: &helper,
        folders: &[folder],
        store: &target.path().join("list.json"),
        limit: Duration::from_secs(20),
    };
    let list = scan.run(Which::New, |_, _, _| true)?;
    let hosts = Arc::new(Plugs::new(helper, list.clone()));

    let wav = target.path().join("Voice.wav");
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: 48_000,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    hound::WavWriter::create(&wav, spec)?.finalize()?;
    let path = target.path().join("Room.brotools");
    let empty = Session::stems(&path, &[wav]).map_err(|e| e.to_string())?;
    let dim = list.found().map(|f| f.0).find(|f| f.name == "Test Dim");
    let dim = dim.ok_or("no VST3 plug-in")?.id.clone();
    // The LV2 one is softer while its work is under way.
    for (format, id, control, value, levels) in [
        ("clap", "org.brotools.test.gain", 7, 0.25, [0.5, 0.25]),
        ("vst3", &dim, 9, 2., [0.5, 1.]),
        (
            "lv2",
            "http://example.org/soft",
            number("level"),
            3.,
            [0.5, 1.5],
        ),
    ] {
        let mut doc = empty.clone();
        doc.tracks[0].inserts = vec![Insert {
            foreign: Some(Foreign {
                format: format.into(),
                id: id.into(),
                name: format.into(),
                ..Foreign::default()
            }),
            ..Insert::default()
        }];
        let own = |doc: &Session| doc.tracks[0].inserts[0].foreign.clone().unwrap_or_default();
        hosts.settle(&mut doc, None);
        let place = Place {
            track: "Voice",
            rate: 48_000,
            how: Use::Play,
            keyed: false,
            watch: None,
        };
        hosts.host(&own(&doc), &place);
        let until = Instant::now() + Duration::from_secs(20);
        let opens = |doc: &Session| {
            std::thread::sleep(Duration::from_millis(5));
            assert!(
                Instant::now() < until,
                "{format}: {:?}",
                hosts.trouble(own(doc).instance)
            );
            !hosts.is_open(own(doc).instance)
        };
        while opens(&doc) {}
        let mut plays = hosts.host(&own(&doc), &place).0.start(48_000);
        while !plays.ready() {
            assert!(Instant::now() < until, "{format}: helper was not ready");
            std::thread::sleep(Duration::from_millis(1));
        }
        let period = Duration::from_secs_f64(BLOCK as f64 / 48_000.);
        let mut heard = Vec::with_capacity(1500);
        for n in 0..1_500u32 {
            if n == 300 {
                let old = doc.clone();
                let next = doc.tracks[0].inserts[0].foreign.as_mut().ok_or("gone")?;
                (next.instance, next.values) = (0, [(control, value)].into());
                let places = hosts.lays(&old, &doc).ok_or("it cannot be laid")?;
                hosts.settle(&mut doc, Some(&old));
                hosts.lay(&old, &doc, &places, &[vec![]]);
            }
            let mut audio = [[0.5; 2]; BLOCK];
            // A descheduled test thread cannot deliver past callbacks. Keep
            // the next deadline relative to this actual block, including block 0.
            let due = Instant::now() + period;
            plays.run(&mut audio);
            heard.push(audio);
            std::thread::sleep(due.saturating_duration_since(Instant::now()));
        }
        // What comes out first is silence, for as long as it is late.
        let mut steps = heard.concat();
        steps.dedup();
        let wanted = [0., levels[0] / 2., levels[1] / 2.].map(|x| [x; 2]);
        let told = hosts.poll(&doc).now;
        assert_eq!((format, &steps[..]), (format, &wanted[..]), "{told:?}");
        let hosting = hosts.hosting(own(&doc).instance).ok_or("gone")?;
        assert_eq!(
            hosting.statuses().iter().map(|s| s.missed()).sum::<u64>(),
            0
        );
    }
    Ok(())
}
fn number(symbol: &str) -> u32 {
    brotools_hosting::lv2::number(symbol.as_bytes())
}
