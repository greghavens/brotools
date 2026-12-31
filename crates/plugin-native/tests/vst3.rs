//! A VST3 plug-in of our own, from the scan to a file with it.
use brotools_engine::{
    MediaPool, Session,
    plugins::{Foreign, Insert},
};
use brotools_hosting::{
    Helper, Hosting, Plugs, Result,
    clap::program,
    scan::{Scan, Which},
};
use std::{path::Path, process::Command, sync::Arc, time::Duration};

const HELPER: &str = env!("CARGO_BIN_EXE_brotools-plugin-helper");

#[test]
fn a_vst3_effect_is_found_and_heard_with_its_settings() -> Result<()> {
    let target = tempfile::tempdir()?;
    let mut cargo = Command::new(env!("CARGO"));
    cargo.args(["build", "--locked", "--offline", "--example", "dim"]);
    cargo.args(["-p", "brotools-plugin-native", "--target-dir"]);
    // Beside the helper, where all but the example is built already.
    let built = Path::new(HELPER).parent().ok_or("no folder")?;
    let root = built.parent().ok_or("no folder")?;
    assert!(cargo.arg(root).status()?.success());
    let (first, last) = (std::env::consts::DLL_PREFIX, std::env::consts::DLL_SUFFIX);
    let library = built.join("examples").join(format!("{first}dim{last}"));
    // As it is installed, with a place for each system.
    let folder = target.path().join("VST3");
    let bundle = folder.join("Dim.vst3");
    let place = match std::env::consts::OS {
        "macos" => "Contents/MacOS/Dim",
        "windows" => "Contents/x86_64-win/Dim.vst3",
        _ => "Contents/x86_64-linux/Dim.so",
    };
    std::fs::create_dir_all(bundle.join(place).parent().ok_or("no folder")?)?;
    std::fs::copy(library, bundle.join(place))?;
    assert_eq!(program(&bundle)?, bundle.join(place));

    let helper = Helper::new(HELPER);
    let scan = Scan {
        helper: &helper,
        folders: &[folder],
        store: &target.path().join("list.json"),
        limit: Duration::from_secs(20),
    };
    let list = scan.run(Which::New, |_, _, _| true)?;
    let all = list.found().map(|f| f.0.clone()).collect::<Vec<_>>();
    assert_eq!(all.len(), 1, "{:?}", list.entries);
    assert_eq!((&*all[0].name, all[0].instrument), ("Test Dim", false));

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
    let mut kept = Foreign {
        format: "vst3".into(),
        id: all[0].id.clone(),
        name: "Dim".into(),
        ..Foreign::default()
    };
    // Its control and its state are taken from one opening to the next.
    let place = list.place(&kept).ok_or("it is nowhere")?;
    let name = place.name(&|| Ok(()))?;
    kept.values = [(7, 0.25)].into();
    let hosting = Hosting::open_kept(helper.clone(), &name, 48_000, &kept)?;
    assert_eq!(hosting.knobs()[0].name, "Level");
    hosting.keep_in(&mut kept);
    assert!(kept.state.is_some());
    kept.values = Default::default();
    let again = Hosting::open_kept(helper.clone(), &name, 48_000, &kept)?;
    assert_eq!(again.knobs()[0].now, 0.25);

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
        let wanted = sample(n).map(|x| x / 4.);
        let near = (0..2).all(|c| (x[c] - wanted[c]).abs() < 1e-6);
        assert!(near, "{n} {x:?} {wanted:?}");
    }
    Ok(())
}
