//! What plug-ins of others bring along to choose from, and the files of VST3.
use brotools_engine::{
    MediaPool, Session,
    plugins::{Foreign, Insert, State},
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
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .
@prefix state: <http://lv2plug.in/ns/ext/state#> .
<http://example.org/soft#gain> a pset:Preset ; lv2:appliesTo <http://example.org/soft> ;
    rdfs:label "Gain" ; state:state [ <http://example.org/soft#times> "3"^^xsd:float ] .
<http://example.org/soft#both> a pset:Preset ; lv2:appliesTo <http://example.org/soft> ;
    rdfs:label "Both" ; lv2:port [ lv2:symbol "level" ; pset:value 0.25 ] ;
    state:state [ <http://example.org/soft#times> "4"^^xsd:float ] .
<http://example.org/soft#local> a pset:Preset ; lv2:appliesTo <http://example.org/soft> ;
    rdfs:label "Local" ; rdfs:seeAlso <presets/choice.ttl> .
<http://example.org/soft#file> a pset:Preset ; lv2:appliesTo <http://example.org/soft> ;
    rdfs:label "File" ; lv2:port [ lv2:symbol "level" ; pset:value 0.5 ] ;
    state:state [ <http://example.org/soft#times> "3"^^xsd:float ; <http://example.org/file> "x.wav"^^atom:Path ] .
<http://example.org/soft#ambiguous> a pset:Preset ; lv2:appliesTo <http://example.org/soft> ;
    rdfs:label "Two" ; state:state [ <http://example.org/soft#times> "3"^^xsd:float, "4"^^xsd:float ] .
<http://example.org/soft#more> a pset:Preset ; lv2:appliesTo <http://example.org/soft> ;
    rdfs:label "More" ; <http://lv2plug.in/ns/ext/state#state> [ <http://example.org/x> 1 ] .
"#;

#[test]
fn lv2_file_references_stay_beneath_their_declaring_document() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let folder = dir.path().join("Soft.lv2");
    std::fs::create_dir_all(folder.join("Data"))?;
    let regular = folder.join("Data/tone.wav");
    std::fs::write(&regular, b"test")?;
    let read = || {
        brotools_hosting::lv2::presets_with_state(&folder, "http://example.org/soft", |_| {
            Some(brotools_hosting::presets::State(vec![1].into()))
        })
    };
    let manifest = folder.join("manifest.ttl");
    let sees = |name: &str| -> Result<bool> {
        let text = SOFT.replace("x.wav", name).replace("LIBRARY", "fixture.so");
        std::fs::write(&manifest, text)?;
        Ok(read()?.iter().any(|p| p.name == "File"))
    };
    assert!(sees("Data/tone.wav")?);
    let marker = "<http://example.org/soft#file>";
    let with_base = std::fs::read_to_string(&manifest)?.replace(
        marker,
        &format!("@base <http://example.org/alternate/> .\n{marker}"),
    );
    std::fs::write(&manifest, with_base)?;
    let remaining = read()?;
    assert!(!remaining.iter().any(|p| p.name == "File"));
    assert!(remaining.iter().any(|p| p.name == "Gain"));
    for name in [
        "Data",
        "missing.wav",
        "Data/../Data/tone.wav",
        "../Soft.lv2/Data/tone.wav",
        "file:///Data/tone.wav",
        "%2e%2e/Data/tone.wav",
    ] {
        assert!(!sees(name)?);
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&regular, folder.join("link.wav"))?;
        std::os::unix::fs::symlink(folder.join("Data"), folder.join("Alias"))?;
        assert!(!sees("link.wav")?);
        assert!(!sees("Alias/tone.wav")?);
        assert!(!sees(regular.to_str().unwrap())?);
    }
    Ok(())
}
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
    cargo.args(["--example", "dim", "--example", "soft", "--example", "gain"]);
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
    put("gain", "Gain.clap")?;
    let soft = format!("{first}soft{last}");
    put("soft", &format!("Soft.lv2/{soft}"))?;
    std::fs::write(
        folder.join("Soft.lv2/manifest.ttl"),
        SOFT.replace("LIBRARY", &soft),
    )?;
    let preset = folder.join("Soft.lv2/presets");
    let data = preset.join("Data");
    std::fs::create_dir_all(&data)?;
    let wave = data.join("sine table.bin");
    std::fs::write(&wave, b"preset")?;
    std::fs::write(
        preset.join("choice.ttl"),
        r#"
@prefix atom: <http://lv2plug.in/ns/ext/atom#> .
@prefix state: <http://lv2plug.in/ns/ext/state#> .
<http://example.org/soft#local> state:state [
    <http://example.org/soft#times> "6"^^<http://www.w3.org/2001/XMLSchema#float> ;
    <http://example.org/file> "Data/sine table.bin"^^atom:Path ] .
"#,
    )?;
    let neighbor = folder.join("Tables.lv2");
    std::fs::create_dir_all(neighbor.join("Data"))?;
    std::fs::write(neighbor.join("Data/tone.bin"), b"table")?;
    std::fs::write(
        neighbor.join("manifest.ttl"),
        r#"<urn:test:neighbor> a <http://lv2plug.in/ns/ext/presets#Preset> ;
        <http://lv2plug.in/ns/lv2core#appliesTo> <http://example.org/soft> ;
        <http://www.w3.org/2000/01/rdf-schema#seeAlso> <neighbor.ttl> ."#,
    )?;
    std::fs::write(
        neighbor.join("neighbor.ttl"),
        r#"
@prefix atom: <http://lv2plug.in/ns/ext/atom#> .
@prefix state: <http://lv2plug.in/ns/ext/state#> .
<urn:test:neighbor> a <http://lv2plug.in/ns/ext/presets#Preset> ;
    <http://lv2plug.in/ns/lv2core#appliesTo> <http://example.org/soft> ;
    <http://www.w3.org/2000/01/rdf-schema#label> "Neighbor" ;
    state:state [ <http://example.org/soft#times> "8"^^<http://www.w3.org/2001/XMLSchema#float> ;
    <http://example.org/file> "Data/tone.bin"^^atom:Path ] .
"#,
    )?;
    // One manifest, two sheets and distinct paths for the same property.
    // The stored state must stay with the original named subject.
    for (file, target_name) in [("manifest.ttl", "second.ttl"), ("neighbor.ttl", "unused")] {
        let path = neighbor.join(file);
        let original = std::fs::read_to_string(&path)?;
        let second = original
            .replace("urn:test:neighbor", "urn:test:second")
            .replace("neighbor.ttl", target_name)
            .replace("Neighbor", "Second bank entry")
            .replace("Data/tone.bin", "Data/second.bin");
        if file == "manifest.ttl" {
            std::fs::write(&path, format!("{original}\n{second}"))?;
        } else {
            std::fs::write(neighbor.join("second.ttl"), second)?;
        }
    }
    std::fs::write(neighbor.join("Data/second.bin"), b"second")?;
    // A third entry uses nested indexes. All links are relative
    // to the document that contains the link, including the media path.
    let manifest = neighbor.join("manifest.ttl");
    let bank_text = std::fs::read_to_string(&manifest)?;
    let first = bank_text.split_once("\n<urn:test:second>").unwrap().0;
    let link = first.replace("urn:test:neighbor", "urn:test:deep");
    std::fs::write(
        &manifest,
        format!(
            "{bank_text}\n{}",
            link.replace("neighbor.ttl", "Banks/contents.ttl")
        ),
    )?;
    let deep = neighbor.join("Banks/Tones");
    std::fs::create_dir_all(deep.join("Data"))?;
    std::fs::write(
        neighbor.join("Banks/contents.ttl"),
        link.replace("neighbor.ttl", "group.ttl"),
    )?;
    std::fs::write(
        neighbor.join("Banks/group.ttl"),
        link.replace("neighbor.ttl", "Tones/list.ttl"),
    )?;
    std::fs::write(
        deep.join("list.ttl"),
        link.replace("neighbor.ttl", "deep.ttl"),
    )?;
    let choice = std::fs::read_to_string(neighbor.join("neighbor.ttl"))?
        .replace("urn:test:neighbor", "urn:test:deep")
        .replace("Neighbor", "Deep preset")
        .replace("\"8\"", "\"10\"");
    std::fs::write(deep.join("deep.ttl"), choice)?;
    std::fs::write(deep.join("Data/tone.bin"), b"table")?;
    let bank = target.path().join("Factory bank");
    std::fs::create_dir_all(bank.join("Nested"))?;
    std::fs::write(bank.join("Half.gain"), "32768")?;
    std::fs::write(bank.join("Nested/Unity.GAIN"), "65536")?;
    std::fs::write(bank.join("Ignored.txt"), "70000")?;
    #[cfg(unix)]
    std::os::unix::fs::symlink(bank.join("Half.gain"), bank.join("Ignore.gain"))?;
    let mut helper = Helper::new(HELPER);
    helper.env = vec![("BROTOOLS_TEST_PLUGIN".into(), "programs".into())];
    helper.env.push((
        "BROTOOLS_TEST_PRESETS".into(),
        bank.clone().into_os_string(),
    ));
    let scan = Scan {
        helper: &helper,
        folders: &[folder],
        store: &target.path().join("list.json"),
        limit: Duration::from_secs(20),
    };
    let list = scan.run(Which::New, |_, _, _| true)?;
    let hosts = Arc::new(Plugs::new(helper.clone(), list.clone()));

    let new = |format: &str, id: &str| Foreign {
        format: format.into(),
        id: id.into(),
        name: format.into(),
        ..Foreign::default()
    };
    let mut gain = new("clap", "org.brotools.test.gain");
    let embedded = hosts.presets(&list, &gain)?;
    assert_eq!(
        embedded.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
        ["Quiet", "Loud", "Half level", "Unity"]
    );
    std::fs::remove_dir_all(&bank)?;
    for (preset, level) in embedded
        .into_iter()
        .zip([16_384u32, 131_072, 32_768, 65_536])
    {
        let state = preset.state.ok_or("missing CLAP state")?;
        assert_eq!(&state.0[4..8], &level.to_le_bytes());
        gain.state = Some(state.clone());
        assert_eq!(hosts.whole(&gain, 48_000, false)?, state);
    }
    let all = list.found().map(|f| f.0);
    let dim = all.into_iter().find(|f| f.name == "Test Dim");
    let mut dim = new("vst3", &dim.ok_or("no VST3 plug-in")?.id);
    let brought = hosts.presets(&list, &dim)?;
    let names = brought.iter().map(|p| &*p.name).collect::<Vec<_>>();
    assert_eq!(names, ["Quiet", "Half", "Loud"]);
    let mut unit = new("lv2", "http://example.org/soft");
    let mut soft = hosts.presets(&list, &unit)?;
    let index = soft
        .iter()
        .position(|p| p.name == "Neighbor")
        .ok_or("missing sibling preset")?;
    let sibling = soft.remove(index).state.ok_or("missing sibling state")?;
    let reference = b"Tables.lv2/Data/tone.bin";
    assert!(sibling.0.starts_with(b"LV2\x02"));
    assert!(sibling.0.windows(reference.len()).any(|w| w == reference));
    let old = neighbor.canonicalize()?;
    let old = old.to_str().ok_or("non-UTF8 fixture")?.as_bytes();
    assert!(!sibling.0.windows(old.len()).any(|w| w == old));
    let at = soft
        .iter()
        .position(|p| p.name == "Second bank entry")
        .ok_or("missing second sheet")?;
    let backup = soft.remove(at).state.ok_or("missing second preset state")?;
    let other_asset = b"Tables.lv2/Data/second.bin";
    assert!(
        backup
            .0
            .windows(other_asset.len())
            .any(|s| s == other_asset)
    );
    assert!(!backup.0.windows(reference.len()).any(|s| s == reference));
    let at = soft
        .iter()
        .position(|p| p.name == "Deep preset")
        .ok_or("missing nested preset")?;
    let deep = soft.remove(at).state.ok_or("missing nested state")?;
    let path = b"Tables.lv2/Banks/Tones/Data/tone.bin";
    assert!(deep.0.starts_with(b"LV2\x02"));
    assert!(deep.0.windows(path.len()).any(|s| s == path));
    assert!(!deep.0.windows(old.len()).any(|s| s == old));
    let local = soft
        .iter()
        .position(|p| p.name == "Local")
        .ok_or("missing local preset")?;
    let local = soft.remove(local);
    let state = local.state.ok_or("missing file state")?;
    let relative = b"presets/Data/sine table.bin";
    assert!(state.0.starts_with(b"LV2\x02"));
    assert!(state.0.windows(relative.len()).any(|w| w == relative));
    let absolute = wave.canonicalize()?;
    let old = absolute.to_str().ok_or("non-UTF8 fixture")?.as_bytes();
    assert!(!state.0.windows(old.len()).any(|w| w == old));
    unit.state = Some(state.clone());
    // The helper restores the mixed state and this fixture reads its float.
    assert!(
        hosts
            .whole(&unit, 48_000, false)?
            .0
            .ends_with(&3f32.to_le_bytes())
    );
    assert_eq!(
        soft.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
        ["Both", "Gain", "Loud"]
    );
    assert_eq!(soft[0].values.all()[0].1, 0.25);
    assert!(soft[1].values.is_empty());
    assert_eq!(soft[2].values.all()[0].1, 2.);
    assert!(soft[2].state.is_none());
    // The fixture writes half the restored multiplier on its next save.
    for (preset, half) in soft.into_iter().zip([2f32, 1.5]) {
        unit.state = preset.state;
        unit.values = preset.values;
        let after = hosts.whole(&unit, 48_000, false)?;
        assert!(after.0.ends_with(&half.to_le_bytes()));
    }

    // Rescan just this installation in its new home. The old tree is gone.
    let moved = target.path().join("New installation");
    std::fs::create_dir(&moved)?;
    std::fs::rename(
        target.path().join("Plug-ins/Soft.lv2"),
        moved.join("Soft.lv2"),
    )?;
    let scan = Scan {
        helper: &helper,
        folders: std::slice::from_ref(&moved),
        store: &target.path().join("moved.json"),
        limit: Duration::from_secs(20),
    };
    let other = scan.run(Which::New, |_, _, _| true)?;
    let relocated = Plugs::new(helper, other);
    unit.state = Some(state);
    unit.values = Default::default();
    assert!(
        relocated
            .whole(&unit, 48_000, false)?
            .0
            .ends_with(&3f32.to_le_bytes())
    );
    // The old sibling still exists, but a reference cannot look back there.
    unit.state = Some(deep.clone());
    assert!(relocated.whole(&unit, 48_000, false).is_err());
    unit.state = Some(backup.clone());
    assert!(relocated.whole(&unit, 48_000, false).is_err());
    unit.state = Some(sibling.clone());
    assert!(relocated.whole(&unit, 48_000, false).is_err());
    std::fs::rename(&neighbor, moved.join("Tables.lv2"))?;
    assert!(!neighbor.exists());
    assert!(
        relocated
            .whole(&unit, 48_000, false)?
            .0
            .ends_with(&4f32.to_le_bytes())
    );
    unit.state = Some(deep);
    assert!(
        relocated
            .whole(&unit, 48_000, false)?
            .0
            .ends_with(&5f32.to_le_bytes())
    );
    for file in [
        "Banks/contents.ttl",
        "Banks/group.ttl",
        "Banks/Tones/list.ttl",
        "Banks/Tones/deep.ttl",
        "Banks/Tones/Data/tone.bin",
    ] {
        let path = moved.join("Tables.lv2").join(file);
        let contents = std::fs::read_to_string(&path)?;
        std::fs::write(&path, format!("{contents}\n# changed"))?;
        assert!(relocated.whole(&unit, 48_000, false).is_err(), "{file}");
        std::fs::write(&path, contents)?;
    }
    unit.state = Some(sibling.clone());
    let peer = moved.join("Tables.lv2/second.ttl");
    let text = std::fs::read_to_string(&peer)?;
    std::fs::write(&peer, format!("{text}\n# revised"))?;
    assert!(relocated.whole(&unit, 48_000, false).is_ok());
    unit.state = Some(backup.clone());
    assert!(relocated.whole(&unit, 48_000, false).is_err());
    std::fs::write(&peer, text)?;
    assert!(relocated.whole(&unit, 48_000, false).is_ok());
    unit.state = Some(sibling);
    let metadata = moved.join("Tables.lv2/neighbor.ttl");
    let saved_metadata = std::fs::read_to_string(&metadata)?;
    std::fs::write(&metadata, format!("{saved_metadata}\n# updated"))?;
    assert!(relocated.whole(&unit, 48_000, false).is_err());
    std::fs::write(&metadata, saved_metadata)?;
    std::fs::write(moved.join("Tables.lv2/Data/tone.bin"), b"other")?;
    assert!(relocated.whole(&unit, 48_000, false).is_err());
    // What was set since its last state is in the file as well.
    dim.values = [(7, 0.25)].into();
    let state = hosts.whole(&dim, 48_000, false)?;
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
    // One of its own takes its place.
    let own = doc.tracks[0].inserts[0].foreign.as_mut().ok_or("gone")?;
    (own.state, own.values) = (None, brought[0].values.clone());
    assert_eq!(level(&doc)?, 0.125);
    Ok(())
}
