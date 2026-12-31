//! The low-pass filter that every Mac has from Apple, from the list to its sound.
#![cfg(target_os = "macos")]
use brotools_engine::{
    MediaPool, Session,
    plugins::{Foreign, Insert},
};
use brotools_hosting::{
    Helper, Hosting, Plugs, Result,
    scan::{Scan, Which},
};
use std::{sync::Arc, time::Duration};

#[test]
fn an_audio_unit_is_found_and_heard_with_its_settings() -> Result<()> {
    let target = tempfile::tempdir()?;
    // The others of the system stay out of this.
    let folder = target.path().join("Components");
    std::fs::create_dir(&folder)?;
    let system = "/System/Library/Components/CoreAudio.component";
    std::os::unix::fs::symlink(system, folder.join("CoreAudio.component"))?;
    let helper = Helper::new(env!("CARGO_BIN_EXE_brotools-plugin-helper"));
    let scan = Scan {
        helper: &helper,
        folders: &[folder],
        store: &target.path().join("list.json"),
        limit: Duration::from_secs(20),
    };
    let list = scan.run(Which::New, |_, _, _| true)?;
    let low = list.found().find(|f| f.0.id == "aufx-lpas-appl");
    let (low, _) = low.ok_or_else(|| format!("{:?}", list.entries))?;
    assert_eq!(
        (&*low.vendor, low.instrument, &low.not),
        ("Apple", false, &None)
    );

    let mut kept = Foreign {
        format: "au".into(),
        id: low.id.clone(),
        name: low.name.clone(),
        // Its cutoff, in Hertz.
        values: [(0, 200.)].into(),
        ..Foreign::default()
    };
    let place = list.place(&kept).ok_or("it is nowhere")?;
    let name = place.name(&|| Ok(()))?;
    let hosting = Hosting::open_kept(helper.clone(), &name, 48_000, &kept)?;
    let knobs = hosting.knobs();
    let cutoff = knobs.iter().find(|k| k.id == 0).ok_or("it has no cutoff")?;
    assert!(cutoff.least < 200. && cutoff.most > 10_000., "{cutoff:?}");
    assert_eq!(cutoff.now, 200.);
    // From here on only its own state knows of that.
    hosting.keep_in(&mut kept);
    assert!(kept.state.is_some());
    kept.values = Default::default();

    // A high tone on the left, and what never moves on the right.
    let wav = target.path().join("Voice.wav");
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: 48_000,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut file = hound::WavWriter::create(&wav, spec)?;
    for n in 0..20_000 {
        let turn = n as f32 / 16. * std::f32::consts::TAU;
        file.write_sample(turn.sin() / 2.)?;
        file.write_sample(0.25f32)?;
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
    for [left, right] in &all.as_chunks::<2>().0[10_000..19_000] {
        assert!(
            left.abs() < 0.02 && (right - 0.25).abs() < 0.01,
            "{left} {right}"
        );
    }
    Ok(())
}
