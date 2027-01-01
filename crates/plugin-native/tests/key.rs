//! The key inputs of plug-ins of others, in all formats that run here.
use brotools_engine::{
    MediaPool, Session,
    audiosuite::{AudioSuite, Files, Handles, Pass, Progress, Target},
    plugins::{Foreign, Insert, Place, Use},
};
use brotools_hosting::{
    Helper, Plugs, Result,
    scan::{Scan, Which},
};
use std::{path::Path, process::Command, sync::Arc, time::Duration};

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
const LONG: usize = 30_000;

/// Each is late, and adds what comes into its key input. So all three in a row only give this
/// sum if each of them gets its key at the very samples of the main sound.
#[test]
fn key_inputs_get_their_source_at_the_same_samples() -> Result<()> {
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
    helper.env = vec![("BROTOOLS_TEST_PLUGIN".into(), "key,late".into())];
    let scan = Scan {
        helper: &helper,
        folders: &[folder],
        store: &target.path().join("list.json"),
        limit: Duration::from_secs(20),
    };
    let list = scan.run(Which::New, |_, _, _| true)?;
    let hosts = Arc::new(Plugs::new(helper, list.clone()));

    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: 48_000,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let main = |n: usize| [(n % 97) as f32 / 1024., (n % 89) as f32 / -1024.];
    let side = |n: usize| [(n % 83) as f32 / 2048., (n % 79) as f32 / 1024.];
    let mut files = vec![];
    for (name, sample) in [
        ("Voice", &main as &dyn Fn(usize) -> [f32; 2]),
        ("Drums", &side),
    ] {
        let wav = target.path().join(format!("{name}.wav"));
        let mut file = hound::WavWriter::create(&wav, spec)?;
        for x in (0..LONG).flat_map(sample) {
            file.write_sample(x)?;
        }
        file.finalize()?;
        files.push(wav);
    }
    let path = target.path().join("Room.brotools");
    let mut doc = Session::stems(&path, &files).map_err(|e| e.to_string())?;
    for id in ["org.brotools.test.gain", "", "http://example.org/soft"] {
        let all = list.found().map(|f| f.0);
        let own = all.into_iter().find(|f| match id {
            "" => f.name == "Test Dim",
            id => f.id == id,
        });
        let own = own.ok_or_else(|| format!("{id}: {:?}", list.entries))?;
        let format = match id.split(':').next() {
            Some("http") => "lv2",
            Some("") => "vst3",
            _ => "clap",
        };
        doc.tracks[0].inserts.push(Insert {
            key: Some("Drums".into()),
            foreign: Some(Foreign {
                format: format.into(),
                id: own.id.clone(),
                name: own.name.clone(),
                ..Foreign::default()
            }),
            ..Insert::default()
        });
    }
    // It goes to the key inputs ahead of its fader.
    doc.tracks[1].gain = 0.;
    let mut pool = MediaPool::default();
    pool.hosts = Some(hosts);
    let out = target.path().join("Out.wav");
    let made = doc.bounce_file(&path, &mut pool, &out, None);
    made.map_err(|e| e.to_string())?;
    let all = hound::WavReader::open(&out)?.into_samples::<f32>();
    let all = all.collect::<std::result::Result<Vec<_>, _>>()?;
    for (n, x) in all.as_chunks::<2>().0.iter().take(LONG).enumerate() {
        let (main, side) = (main(n), side(n));
        // The last one has one channel.
        let sum = [0, 1].map(|c| main[c] + 3. * side[c]);
        let wanted = (sum[0] + sum[1]) / 2.;
        let near = x.iter().all(|x| (x - wanted).abs() < 1e-6);
        assert!(near, "{n} {x:?} {wanted}");
    }
    // The first one in AudioSuite, which writes a new clip.
    let place = Place {
        track: "AudioSuite",
        rate: 48_000,
        how: Use::Print,
        keyed: true,
        watch: None,
    };
    let mut insert = std::mem::take(&mut doc.tracks[0].inserts).remove(0);
    let hosts = pool.hosts.as_ref().ok_or("no plug-ins")?;
    insert.outside = insert.foreign.as_ref().map(|f| hosts.host(f, &place));
    let job = AudioSuite {
        insert,
        files: Files::Individual,
        pass: Pass::ClipByClip,
        handles: Handles::Frames(0),
        multi: true,
        reverse: false,
    };
    let target = Target {
        tracks: [0].into(),
        range: 100..20_000,
        clip: None,
    };
    let made = job.render(&doc, &path, &mut pool, &target, &Progress::default());
    let (_, files) = made.map_err(|e| e.to_string())?;
    let all = hound::WavReader::open(&files[0])?.into_samples::<f32>();
    let all = all.collect::<std::result::Result<Vec<_>, _>>()?;
    for (n, x) in all.as_chunks::<2>().0.iter().take(19_900).enumerate() {
        let (main, side) = (main(n + 100), side(n + 100));
        let near = (0..2).all(|c| (x[c] - main[c] - side[c]).abs() < 1e-6);
        assert!(near, "AudioSuite {n} {x:?}");
    }
    Ok(())
}
