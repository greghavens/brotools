//! CPU-only timing probe. No devices, playback thread or scheduling changes.
use brotools_engine::{GainPoint, Result, Session};
use std::{hint::black_box, time::Instant};
fn main() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("bench.brotools");
    let wav = dir.path().join("impulse.wav");
    let mut writer = hound::WavWriter::create(
        &wav,
        hound::WavSpec {
            channels: 1,
            sample_rate: 48000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )?;
    for i in 0..8192 {
        writer.write_sample(if i % 127 == 0 { 128i16 } else { 0 })?;
    }
    writer.finalize()?;
    let base = Session::stems(&path, &[wav])?;
    println!("scenario,tracks,regions,frames,queries,median_ns,p99_ns,max_ns,over_budget");
    for (name, tracks, count) in [
        ("sparse", 1, 65536),
        ("dense", 128, 1),
        ("edits", 64, 256),
        ("automation", 128, 1),
        ("loop", 128, 1),
        ("routed", 128, 1),
        ("routed-automation", 128, 1),
        ("routed-loop-ramp", 128, 1),
    ] {
        let mut doc = base.clone();
        let mut track = doc.tracks.remove(0);
        let clip = track.clips.remove(0);
        for i in 0..count {
            let mut c = clip.clone();
            c.start = i * 8192;
            track.clips.push(c);
        }
        if name.ends_with("automation") {
            track.gain_points = (0..8192)
                .map(|frame| GainPoint {
                    frame,
                    gain: (frame % 100) as f32 / 100.,
                    step: false,
                })
                .collect();
        }
        doc.tracks = vec![track; tracks];
        if name.starts_with("routed") {
            use brotools_engine::{Send, Track};
            for t in &mut doc.tracks {
                t.routing.output = Some("Main".into());
                t.routing.sends.push(Send {
                    bus: "Cue".into(),
                    gain: 0.25,
                    pre_fader: true,
                    pan: None,
                    ..Default::default()
                });
                t.routing.sends.push(Send {
                    bus: "Echo".into(),
                    gain: 0.125,
                    pre_fader: false,
                    pan: None,
                    ..Default::default()
                });
            }
            for bus in ["Main", "Cue", "Echo"] {
                doc.tracks.push(Track::auxiliary(bus.into()));
            }
        }
        let mut player = doc.prepare(&path)?;
        let mixer = player.mixer();
        if name == "loop" || name == "routed-loop-ramp" {
            player.set_loop(Some(0..1))?;
            player.enable_monitoring();
        } else if name == "automation" || name.starts_with("routed") {
            player.enable_monitoring();
        }
        for size in [16, 64, 256, 1024, 4096] {
            let mut block = vec![[0.; 2]; size];
            let mut times = Vec::with_capacity(2000);
            let budget = (size as u128 * 1_000_000_000) / 48_000;
            for i in 0..2100u64 {
                let frame = ((i * 22193) % count) * 8192 + i % 4096;
                player.seek(frame);
                player.play();
                if name == "routed-loop-ramp" {
                    doc.tracks[0].gain = if i % 2 == 0 { 0.25 } else { 0.75 };
                    mixer.set(0, &doc.tracks[0]);
                }
                let now = Instant::now();
                player.render(black_box(&mut block));
                let ns = now.elapsed().as_nanos();
                black_box(&block);
                if i >= 100 {
                    times.push(ns);
                }
            }
            times.sort_unstable();
            println!(
                "{name},{tracks},{},{size},{},{},{},{},{}",
                tracks as u64 * count,
                times.len(),
                times[999],
                times[1979],
                times[1999],
                times.iter().filter(|&&n| n > budget).count()
            );
        }
    }
    Ok(())
}
