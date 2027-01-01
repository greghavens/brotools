//! An LV2 plug-in of our own, from its files to one with its sound.
use brotools_engine::{
    MediaPool, Session,
    plugins::{Foreign, Insert},
};
use brotools_hosting::{
    Helper, Hosting, Plugs, Result,
    scan::{Scan, Which},
};
use std::{path::Path, process::Command, sync::Arc, time::Duration};

const HELPER: &str = env!("CARGO_BIN_EXE_brotools-plugin-helper");
const MANIFEST: &str = r#"
@prefix lv2: <http://lv2plug.in/ns/lv2core#> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> . # as in most of them
<http://example.org/soft> a lv2:Plugin, lv2:AmplifierPlugin ;
    lv2:binary <LIBRARY> ; rdfs:seeAlso <so%66t.ttl> .
<http://example.org/hard> a lv2:Plugin ; lv2:binary <LIBRARY> ; rdfs:seeAlso <soft.ttl> .
"#;
const ABOUT: &str = r#"
@prefix lv2: <http://lv2plug.in/ns/lv2core#> .
@prefix doap: <http://usefulinc.com/ns/doap#> .
@prefix foaf: <http://xmlns.com/foaf/0.1/> .
@prefix atom: <http://lv2plug.in/ns/ext/atom#> .
PREFIX urid: <http://lv2plug.in/ns/ext/urid#>
<http://example.org/soft> doap:name "Leise"@de, "Soft \"Test\"" ;
    doap:maintainer [ foaf:name """Bro
Tools""" ; ] ;
    lv2:minorVersion 2 ; lv2:microVersion 4 ;
    lv2:requiredFeature urid:map , <http://lv2plug.in/ns/ext/worker#schedule> ; lv2:optionalFeature lv2:hardRTCapable ;
    lv2:port [ a lv2:AudioPort, lv2:InputPort ; lv2:index 0 ; lv2:symbol "in" ],
        [ a lv2:OutputPort, lv2:AudioPort ; lv2:index 1 ; lv2:symbol "out" ] ,
        [ a lv2:InputPort , lv2:ControlPort ; lv2:index 2 ; lv2:symbol "level" ; lv2:name "Level" ;
          lv2:default 1.0 ; lv2:minimum 0 ; lv2:maximum 4e0 ;
          <http://lv2plug.in/ns/extensions/units#unit> <http://lv2plug.in/ns/extensions/units#db> ;
          lv2:scalePoint [ <http://www.w3.org/1999/02/22-rdf-syntax-ns#value> 1.0 ] ,
            [ <http://www.w3.org/1999/02/22-rdf-syntax-ns#value> 4 ;
              <http://www.w3.org/2000/01/rdf-schema#label> "Full" ] ] ,
        [ a lv2:OutputPort, lv2:ControlPort ; lv2:index 3 ; lv2:symbol "late" ;
          lv2:portProperty lv2:reportsLatency ] ,
        [ a lv2:InputPort, atom:AtomPort ; lv2:index 4 ; lv2:symbol "events" ] .
<http://example.org/hard> doap:name "Hard" ;
    lv2:requiredFeature <http://lv2plug.in/ns/ext/state#makePath> .
"#;

#[test]
fn an_lv2_effect_is_found_and_heard_with_its_settings() -> Result<()> {
    let target = tempfile::tempdir()?;
    // Beside the helper, where all but the example is built already.
    let built = Path::new(HELPER).parent().ok_or("no folder")?;
    let mut cargo = Command::new(env!("CARGO"));
    cargo.args(["build", "--locked", "--offline", "--example", "soft"]);
    cargo.args(["-p", "brotools-plugin-native", "--target-dir"]);
    let root = built.parent().ok_or("no folder")?;
    assert!(cargo.arg(root).status()?.success());
    let (first, last) = (std::env::consts::DLL_PREFIX, std::env::consts::DLL_SUFFIX);
    let folder = target.path().join("LV2");
    let bundle = folder.join("Soft.lv2");
    std::fs::create_dir_all(&bundle)?;
    let library = format!("{first}soft{last}");
    // It can also lie elsewhere, with a link to it in the bundle.
    let own = match cfg!(unix) {
        true => target.path().join(&library),
        false => bundle.join(&library),
    };
    std::fs::copy(built.join("examples").join(&library), &own)?;
    #[cfg(unix)]
    std::os::unix::fs::symlink(&own, bundle.join(&library))?;
    std::fs::write(
        bundle.join("manifest.ttl"),
        MANIFEST.replace("LIBRARY", &library),
    )?;
    std::fs::write(bundle.join("soft.ttl"), ABOUT)?;

    let helper = Helper::new(HELPER);
    let scan = Scan {
        helper: &helper,
        folders: &[folder],
        store: &target.path().join("list.json"),
        limit: Duration::from_secs(20),
    };
    let list = scan.run(Which::New, |_, _, _| true)?;
    let all = list.found().map(|f| f.0.clone()).collect::<Vec<_>>();
    let [soft, hard] = &all[..] else {
        panic!("{:?}", list.entries);
    };
    let told = (&*soft.name, &*soft.vendor, &*soft.version, &soft.not);
    assert_eq!(told, ("Soft \"Test\"", "Bro Tools", "2.4", &None));
    assert!(
        hard.not
            .as_ref()
            .is_some_and(|n| n.contains("state#makePath"))
    );

    let mut kept = Foreign {
        format: "lv2".into(),
        id: soft.id.clone(),
        name: "Soft".into(),
        values: [(brotools_hosting::lv2::number(b"level"), 0.5)].into(),
        ..Foreign::default()
    };
    let place = list.place(&kept).ok_or("it is nowhere")?;
    let name = place.name(&|| Ok(()))?;
    let hosting = Hosting::open_kept(helper.clone(), &name, 48_000, &kept)?;
    let knobs = hosting.knobs();
    assert_eq!(
        (knobs.len(), &*knobs[0].name, knobs[0].most),
        (1, "Level", 4.)
    );
    assert_eq!([1., 4.].map(|x| knobs[0].text(x)), ["1.00 dB", "Full"]);
    // Its control and its own state are in what is kept.
    hosting.keep_in(&mut kept);
    kept.values = Default::default();

    let wav = target.path().join("Voice.wav");
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: 48_000,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let sample = |n: usize| [(n % 97) as f32 / 200., (n % 89) as f32 / -200.];
    let mut file = hound::WavWriter::create(&wav, spec)?;
    for x in (0..20_000).flat_map(sample) {
        file.write_sample(x)?;
    }
    file.finalize()?;
    let path = target.path().join("Room.brotools");
    let mut doc = Session::stems(&path, &[wav]).map_err(|e| e.to_string())?;
    doc.tracks[0].inserts = vec![Insert {
        foreign: Some(kept),
        ..Insert::default()
    }];
    let mut pool = MediaPool::default();
    pool.hosts = Some(Arc::new(Plugs::new(helper, list)));
    let out = target.path().join("Out.wav");
    let made = doc.bounce_file(&path, &mut pool, &out, None);
    made.map_err(|e| e.to_string())?;
    let all = hound::WavReader::open(&out)?.into_samples::<f32>();
    let all = all.collect::<std::result::Result<Vec<_>, _>>()?;
    for (n, x) in all.as_chunks::<2>().0.iter().take(20_000).enumerate() {
        // One channel, half as loud by its control and again by its state.
        let [left, right] = sample(n);
        let wanted = (left + right) / 2. / 4.;
        let near = x.iter().all(|x| (x - wanted).abs() < 1e-6);
        assert!(near, "{n} {x:?} {wanted}");
    }
    Ok(())
}
