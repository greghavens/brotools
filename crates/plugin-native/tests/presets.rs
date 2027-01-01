//! What plug-ins of others bring along to choose from, and the files of VST3.
use brotools_engine::{
    MediaPool, Session,
    plugins::{Foreign, Hosts, Insert, Place, State, Use},
};
use brotools_hosting::{
    Helper, Plugs, Result,
    presets::{read_vst, write_vst},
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
@prefix pset: <http://lv2plug.in/ns/ext/presets#> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
<http://example.org/soft#loud> a pset:Preset ; lv2:appliesTo <http://example.org/soft> ;
    rdfs:label "Loud" ; lv2:port [ lv2:symbol "level" ; pset:value 2.0 ] .
<http://example.org/soft#more> a pset:Preset ; lv2:appliesTo <http://example.org/soft> ;
    rdfs:label "More" ; <http://lv2plug.in/ns/ext/state#state> [ <http://example.org/x> 1 ] .
"#;

#[test]
fn presets_are_named_heard_and_go_through_files() -> Result<()> {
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
    cargo.args(["--example", "dim", "--example", "soft"]);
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

    let new = |format: &str, id: &str| Foreign {
        format: format.into(),
        id: id.into(),
        name: format.into(),
        ..Foreign::default()
    };
    let all = list.found().map(|f| f.0);
    let dim = all.into_iter().find(|f| f.name == "Test Dim");
    let mut dim = new("vst3", &dim.ok_or("no VST3 plug-in")?.id);
    let brought = hosts.presets(&dim)?;
    let names = brought.iter().map(|p| &*p.name).collect::<Vec<_>>();
    assert_eq!(names, ["Quiet", "Half", "Loud"]);
    // One that has more than controls is left out.
    let soft = hosts.presets(&new("lv2", "http://example.org/soft"))?;
    let soft = soft.iter().map(|p| (&*p.name, p.values.all()[0].1));
    assert_eq!(soft.collect::<Vec<_>>(), [("Loud", 2.)]);

    // What was set since its last state is in the file as well.
    dim.values = [(7, 0.25)].into();
    let state = hosts.whole(&dim, 48_000)?;
    let file = write_vst(&state.0, &dim.id)?;
    assert_eq!(
        (&file[..8], &file[8..40]),
        (&b"VST3\x01\0\0\0"[..], dim.id.as_bytes())
    );
    let at = i64::from_le_bytes(file[40..48].try_into()?) as usize;
    assert_eq!(&file[at..at + 12], b"List\x01\0\0\0Comp");
    assert!(read_vst(&file, &"0".repeat(32)).is_err() && read_vst(&file[..at], &dim.id).is_err());
    dim.values = Default::default();
    dim.state = Some(State(read_vst(&file, &dim.id)?.into()));

    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: 48_000,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let wav = target.path().join("Voice.wav");
    let mut file = hound::WavWriter::create(&wav, spec)?;
    (0..8_000).try_for_each(|_| file.write_sample(0.5f32))?;
    file.finalize()?;
    let path = target.path().join("Room.brotools");
    let mut doc = Session::stems(&path, &[wav]).map_err(|e| e.to_string())?;
    doc.tracks[0].inserts = vec![Insert {
        foreign: Some(dim),
        ..Insert::default()
    }];
    let mut pool = MediaPool::default();
    pool.hosts = Some(hosts.clone());
    let out = target.path().join("Out.wav");
    let mut level = |doc: &Session| -> Result<f32> {
        let _ = std::fs::remove_file(&out);
        let made = doc.bounce_file(&path, &mut pool, &out, None);
        made.map_err(|e| e.to_string())?;
        let sample = hound::WavReader::open(&out)?
            .into_samples::<f32>()
            .nth(4_000);
        Ok(sample.ok_or("no sound")?? * 2.)
    };
    assert_eq!(level(&doc)?, 0.25);
    // One of its own takes its place, and until that is open the one from before plays.
    let place = Place {
        track: "Voice",
        rate: 48_000,
        how: Use::Play,
        keyed: false,
        watch: None,
    };
    hosts.settle(&mut doc, None);
    let own = |doc: &Session| doc.tracks[0].inserts[0].foreign.clone().unwrap_or_default();
    hosts.host(&own(&doc), &place);
    while !hosts.is_open(own(&doc).instance) {
        std::thread::sleep(Duration::from_millis(5));
    }
    let old = doc.clone();
    let insert = &mut doc.tracks[0].inserts[0];
    let mut next = own(&old);
    (next.instance, next.state) = (0, None);
    next.values.clone_from(&brought[0].values);
    insert.foreign = Some(next);
    hosts.settle(&mut doc, Some(&old));
    let now = hosts.host(&own(&doc), &place);
    assert!(now.0.opens() && now.0.latency() > 32);
    assert_eq!(level(&doc)?, 0.125);
    Ok(())
}
