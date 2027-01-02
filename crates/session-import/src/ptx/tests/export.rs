//! A Bro Tools session as a new PTX session.
use super::super::export::{BLANK, SKELETONS, blanks, export};
use super::super::lanes;
use super::recordings::Song;
use super::start::start;
use super::*;
use brotools_engine::{FadeShape, Fades, MediaPool, Pan, Track};
use std::sync::Arc;

/// No track of a user is called like this.
const TRACKS: [&str; 3] = [
    "Blank \u{2020} mono",
    "Blank \u{2020} stereo",
    "Blank \u{2020} bus",
];
/// The document that an export begins with. The files in the source are these.
fn skeleton(depths: usize) -> Vec<u8> {
    start(TRACKS, &blanks(depths), BLANK)
}

#[test]
fn a_session_becomes_a_new_ptx_session() {
    for (n, kept) in (1..).zip(SKELETONS) {
        if let Ok(to) = std::env::var("MAKE_SKELETON") {
            fs::write(
                Path::new(&to).join(format!("skeleton-{n}.dat")),
                skeleton(n),
            )
            .unwrap();
            continue;
        }
        assert!(kept == skeleton(n));
    }
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("Own");
    fs::create_dir_all(home.join("More")).unwrap();
    wav(&home.join("Voice.wav"), 1, 20_000);
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: 48_000,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut float = hound::WavWriter::create(home.join("More/voice.wav"), spec).unwrap();
    (0..60_000).for_each(|n| float.write_sample(n as f32 / 60_000.).unwrap());
    float.finalize().unwrap();
    let project = home.join("Own.brotools");
    let files = ["Voice.wav", "More/voice.wav"].map(|f| home.join(f));
    let mut now = Session::stems(&project, &files).unwrap();
    now.tracks[1].name = "Wide".into();
    let faded = Fades {
        in_shape: FadeShape::Linear,
        out_shape: FadeShape::Linear,
        first: 1_000,
        end: 9_000,
        fade_in: 300,
        fade_out: 70,
    };
    let clip = &mut now.tracks[0].clips[0];
    (clip.start, clip.offset, clip.frames) = (4_000, 1_000, 8_000);
    clip.fades = Some(faded);
    let mut third = now.tracks[0].clone();
    third.name = "Quiet".into();
    // What the numbers of colors mean is not known, so they only go back.
    third.props.comments = "Second mic\nkeep".into();
    third.props.file_color = Some(44);
    third.clips[0].props.file_color = Some(45);
    (third.gain, third.mute) = (0.5011872, true);
    third.pan = Some(Pan {
        left: -0.5,
        right: None,
        center: -3.,
    });
    third.routing.output = Some("Verb".into());
    now.tracks.extend([third, Track::auxiliary("Verb".into())]);
    now.bind_media(&project).unwrap();

    let to = dir.path().join("Song v1.2");
    let mut annotated = now.clone();
    annotated.grouping.project_notes = "Keep this in the native session".into();
    annotated.grouping.film.offset = -16;
    annotated.grouping.saturation.enabled = true;
    annotated.grouping.saturation.drive = -60;
    annotated.tracks[2].props.saturation.pre = true;
    annotated.tracks[2].props.automation.suspended.volume = true;
    annotated.tracks[2].props.recording_id = Some([1, 2, 3, 4]);
    annotated.tracks[2].clips[0].props.recorded_on = Some([1, 2, 3, 4]);
    annotated.tracks[2].clips[0].props.amp = Some(Default::default());
    annotated.tracks[2].clips[0].props.effects = Some(Default::default());
    annotated.tracks[2].set_trim_points(
        vec![brotools_engine::GainPoint {
            frame: 0,
            gain: 0.75,
            step: true,
        }]
        .into(),
    );
    let staged = as_built(|| export(&annotated, (&project, &MediaPool::default()), &to)).unwrap();
    assert_eq!(
        staged.missing,
        vec![(
            "Session".into(),
            vec![
                "Native recording track IDs".into(),
                "Bro Amp clip settings".into(),
                "Clip Effects on Quiet (render first to include the sound)".into(),
                "Mixer Saturation placement and bypass on Quiet".into(),
                "Separate Trim automation on Quiet (coalesced)".into(),
                "Suspended automation lanes on Quiet".into(),
                "Mixer Saturation master settings and processing (bounce the mix to include the sound)".into(),
                "Project Notes".into(),
                "Feet+Frames rate and offset".into()
            ]
        )]
    );
    drop(staged);
    assert_eq!(annotated.grouping.film.offset, -16);
    assert!(annotated.tracks[2].props.saturation.pre);
    assert!(annotated.grouping.saturation.enabled);
    assert_eq!(annotated.grouping.saturation.drive, -60);
    assert!(annotated.tracks[2].suspended().volume);
    assert!(annotated.tracks[2].has_trim());
    assert_eq!(
        annotated.tracks[2].clips[0].props.recorded_on,
        Some([1, 2, 3, 4])
    );
    assert!(annotated.tracks[2].clips[0].props.effects.is_some());
    assert!(!to.exists());
    assert_eq!(
        &*annotated.grouping.project_notes,
        "Keep this in the native session"
    );
    let mut fixed = now.clone();
    fixed.set_tempo(960, Some(400_000)).unwrap();
    fixed.set_manual_tempo(Some(600_000)).unwrap();
    let fixed_path = dir.path().join("Fixed");
    let save = as_built(|| export(&fixed, (&project, &MediaPool::default()), &fixed_path)).unwrap();
    assert_eq!(
        save.missing,
        vec![(
            "Session".into(),
            vec![
                "Inactive conductor tempo map".into(),
                "Manual Tempo mode and remembered BPM".into()
            ]
        )]
    );
    assert_eq!(fixed.manual_tempo(), Some(600_000));
    fixed.set_manual_tempo(None).unwrap();
    assert_eq!(fixed.song.as_ref().unwrap().events.len(), 1);
    let mut curve = now.clone();
    curve.set_tempo(960, Some(400_000)).unwrap();
    curve.connect_tempo(0, true).unwrap();
    let trial = as_built(|| export(&curve, (&project, &MediaPool::default()), &to)).unwrap();
    assert_eq!(trial.missing.len(), 1);
    assert_eq!(trial.missing[0].1.len(), 1);
    assert!(trial.missing[0].1[0].contains("continuous tempo interpolation"));
    drop(trial);
    assert_eq!(curve.grouping.tempo_links, [[0, 960]]);
    assert!(!to.exists());
    let path = save.finish().unwrap();
    let reopened = open(&path, &Choices::default()).unwrap().session;
    let score = brotools_engine::midi::Score::compile(&reopened).unwrap();
    assert_eq!(score.tempo_events(), [(0, 0, 600_000)]);
    assert!(!to.exists());
    let made = as_built(|| export(&now, (&project, &MediaPool::default()), &to)).unwrap();
    assert_eq!(made.missing, []);
    assert!(!to.exists());
    let path = made.finish().unwrap();
    assert_eq!(path, to.join("Song v1.2.ptx"));
    let raw = fs::read(&path).unwrap();
    let doc = Document::decode(&raw).unwrap();
    assert_eq!(doc.media.len(), 2);
    assert!(
        doc.clips
            .iter()
            .all(|c| c.media < 2 && !c.name.starts_with("Blank "))
    );
    assert_eq!(fs::read_dir(to.join("Audio Files")).unwrap().count(), 2);
    check::indexed(&raw).unwrap();
    let there = open(&path, &Choices::default()).unwrap().session;
    let names = there.tracks.iter().map(|t| t.name.as_str());
    assert_eq!(
        names.collect::<Vec<_>>(),
        ["Voice", "Wide", "Quiet", "Verb"]
    );
    let clips = |n: usize| &there.tracks[n].clips[0];
    assert_eq!(
        (clips(0).start, clips(0).offset, clips(0).frames),
        (4_000, 1_000, 8_000)
    );
    assert_eq!(clips(0).fades, Some(faded));
    assert_eq!(clips(1).frames, 30_000);
    assert_eq!(clips(1).media, Path::new("Audio Files/voice-02.wav"));
    let quiet = &there.tracks[2];
    assert_eq!(quiet.routing.output.as_deref(), Some("Verb"));
    assert!(quiet.mute && (quiet.gain - 0.5011872).abs() < 1e-4);
    assert!((quiet.pan.unwrap().left + 0.5).abs() < 0.006);
    assert_eq!(quiet.props.comments, "Second mic\nkeep");
    let colors = (quiet.props.file_color, quiet.clips[0].props.file_color);
    assert_eq!(colors, (Some(44), Some(45)));
    assert!(
        there.tracks[0].props.comments.is_empty() && there.tracks[3].props.file_color.is_none()
    );
    // Without a pan it was three decibels louder than one in the center.
    assert!((there.tracks[0].gain - 1.4125).abs() < 0.01);
    // Two existing mono rows have separate strip IDs, playlists and
    // outputs. Renaming one must not transfer either row's edits.
    let loaded = open(&path, &Choices::default()).unwrap();
    let original = loaded.original.unwrap();
    let mut repeated = loaded.session;
    assert_eq!(original.path(), path);
    let mut mixed = repeated.clone();
    for i in [0, 2] {
        mixed.tracks[i].name = "Wide".into();
    }
    let refused = original.rewrite(&mixed).unwrap();
    assert_eq!(refused.missing, ["Wide: name", "Wide: name"]);
    assert!(refused.bytes == raw);
    assert_eq!(original.path(), path);
    assert!(fs::read(original.path()).unwrap() == raw);
    let owners = [0, 2].map(|i| repeated.tracks[i].origin.unwrap());
    assert_ne!(owners[0], owners[1]);
    repeated.tracks[2].name = repeated.tracks[0].name.clone();
    repeated.tracks[2].clips[0].start += 200;
    let written = original.rewrite(&repeated).unwrap();
    assert!(written.missing.is_empty(), "{:?}", written.missing);
    check::indexed(&written.bytes).unwrap();
    let ids = |raw: &[u8]| {
        Document::decode(raw)
            .unwrap()
            .mixer
            .unwrap()
            .unwrap()
            .strips
            .into_iter()
            .map(|s| s.id)
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(&raw), ids(&written.bytes));
    let shared = path.with_file_name("Same.ptx");
    fs::write(&shared, &written.bytes).unwrap();
    let reopened = open(&shared, &Choices::default()).unwrap();
    let mut again = reopened.session;
    for (i, origin) in [0, 2].into_iter().zip(owners) {
        let row = &again.tracks[i];
        assert_eq!(row.origin, Some(origin));
        assert_eq!(row.name, "Voice");
        assert_eq!(row.clips, repeated.tracks[i].clips);
        assert_eq!(row.routing, repeated.tracks[i].routing);
        assert_eq!(row.props.comments, repeated.tracks[i].props.comments);
        assert_eq!(row.mute, repeated.tracks[i].mute);
    }
    let restored = reopened.original.unwrap();
    assert_eq!(restored.path(), shared);
    assert!(restored.rewrite(&again).unwrap().bytes == written.bytes);
    again.tracks[0].mute = true;
    again.tracks[2].name = "Other".into();
    let edited = restored.rewrite(&again).unwrap();
    assert!(edited.missing.is_empty(), "{:?}", edited.missing);
    assert_eq!(ids(&raw), ids(&edited.bytes));
    assert_eq!(edited.reopened.tracks[0].name, "Voice");
    assert!(edited.reopened.tracks[0].mute);
    assert_eq!(edited.reopened.tracks[2].name, "Other");
    assert_eq!(edited.reopened.tracks[2].clips, repeated.tracks[2].clips);
    assert_eq!(original.path(), path);
    assert!(fs::read(original.path()).unwrap() == raw);
    assert!(fs::read(restored.path()).unwrap() == written.bytes);
    // Fresh direct mono strips can share a label. Each must remain
    // independently addressable after export, save and another reopen.
    let mut mono = now.clone();
    mono.tracks = vec![now.tracks[0].clone(), now.tracks[2].clone()];
    mono.tracks[1].routing.output = None;
    mono.tracks[1].name = "Voice".into();
    mono.tracks[1].clips[0].start += 200;
    let before = mono.clone();
    let target = dir.path().join("Two Voices");
    let staged = as_built(|| export(&mono, (&project, &MediaPool::default()), &target)).unwrap();
    assert!(staged.missing.is_empty(), "{:?}", staged.missing);
    let file = staged.finish().unwrap();
    let bytes = fs::read(&file).unwrap();
    check::indexed(&bytes).unwrap();
    let rows = ids(&bytes);
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|id| *id != [0; 8]));
    assert_ne!(rows[0], rows[1]);
    let opened = open(&file, &Choices::default()).unwrap();
    let base = opened.original.unwrap();
    let tracks = &opened.session.tracks;
    assert_eq!(tracks.len(), 2);
    assert_ne!(tracks[0].origin.unwrap(), tracks[1].origin.unwrap());
    // A retained save has no fresh track IDs. It cannot stand in for
    // an export, even if one missing peer leaves only unique names.
    let retained = base.rewrite(&opened.session).unwrap();
    assert!(retained.bytes == bytes);
    let mut missing = opened.session.clone();
    missing.tracks.pop();
    for seen in [&opened.session, &missing] {
        assert!(super::super::newcomers::verify_mono("", &retained, seen).is_err());
    }
    // Recreate the writer's state in the same media folder. Changing
    // the staged file alone must fail even with both labels and IDs intact.
    {
        use super::super::{newcomers::verify_mono, original::Original};
        let staged = file.with_file_name("Verify.ptx");
        let blank = super::super::export::skeleton(mono.sample_rate).unwrap();
        let seed = brotools_engine::sha256(&blank);
        let fresh = Original::blank(&staged, blank, &staged.with_extension("brotools"));
        let mut wanted = opened.session.clone();
        for track in &mut wanted.tracks {
            track.origin = None;
        }
        let mut writer = as_built(|| fresh.write_export(&wanted, true)).unwrap();
        assert_eq!(writer.numbers.len(), 2);
        fs::write(&staged, &writer.bytes).unwrap();
        let first = open(&staged, &Choices::default()).unwrap();
        verify_mono(&seed, &writer, &first.session).unwrap();
        let mut routed = first.session.clone();
        routed.tracks[1].routing.output = Some("Other".into());
        assert!(verify_mono(&seed, &writer, &routed).is_err());

        let mut moved = first.session.clone();
        moved.tracks[0].clips[0].start += 100;
        let changed = first.original.unwrap().rewrite(&moved).unwrap();
        assert!(changed.missing.is_empty());
        assert_eq!(ids(&writer.bytes), ids(&changed.bytes));
        let sibling = file.with_file_name("Moved.ptx");
        fs::write(&sibling, &changed.bytes).unwrap();
        let actual = open(&sibling, &Choices::default()).unwrap().session;
        assert_eq!(actual.tracks, moved.tracks);
        writer.bytes = changed.bytes;
        assert!(verify_mono(&seed, &writer, &actual).is_err());
    }
    for (i, row) in tracks.iter().enumerate() {
        let source = &mono.tracks[i];
        assert_eq!(row.name, "Voice");
        assert_eq!(row.mute, source.mute);
        assert_eq!(row.routing, source.routing);
        assert_eq!(row.props.comments, source.props.comments);
        assert_eq!(row.clips[0].start, source.clips[0].start);
        assert_eq!(row.clips[0].fades, source.clips[0].fades);
        let mut edit = opened.session.clone();
        edit.tracks[i].clips[0].start += 500;
        edit.tracks[i].mute = !row.mute;
        edit.tracks[i].name = "Edited".into();
        let next = base.rewrite(&edit).unwrap();
        assert!(next.missing.is_empty(), "{:?}", next.missing);
        assert_eq!(ids(&next.bytes), rows);
        let other = file.with_file_name(format!("Edited-{i}.ptx"));
        fs::write(&other, &next.bytes).unwrap();
        let saved = open(&other, &Choices::default()).unwrap().session;
        assert_eq!(saved.tracks.len(), 2);
        for (after, want) in saved.tracks.iter().zip(&edit.tracks) {
            assert_eq!(after.origin, want.origin);
            assert_eq!(after.name, want.name);
            assert_eq!(after.clips, want.clips);
            assert_eq!(after.mute, want.mute);
            assert_eq!(after.routing, want.routing);
            assert_eq!(after.props.comments, want.props.comments);
        }
    }
    assert!(mono == before);
    assert!(fs::read(&file).unwrap() == bytes);
    // Stereo owns a strip origin and consumes two audio origins.
    // Reopening either order must leave all three rows independent.
    for wide in 0..=2 {
        use super::super::save::{Origin, origin};
        let mut mixed = mono.clone();
        mixed.tracks.insert(wide, now.tracks[1].clone());
        let before = mixed.clone();
        let target = dir.path().join(format!("Stereo-{wide}"));
        let made = as_built(|| export(&mixed, (&project, &MediaPool::default()), &target)).unwrap();
        assert!(
            made.missing.is_empty(),
            "stereo row {wide} {:?}",
            made.missing
        );
        let path = made.finish().unwrap();
        let bytes = fs::read(&path).unwrap();
        check::indexed(&bytes).unwrap();
        let doc = Document::decode(&bytes).unwrap();
        assert_eq!(doc.playlists.len(), 4);
        let rows = ids(&bytes);
        assert_eq!(rows.len(), 3);
        assert_eq!(
            rows.iter().collect::<std::collections::BTreeSet<_>>().len(),
            3
        );
        let loaded = open(&path, &Choices::default()).unwrap();
        let mut edit = loaded.session;
        assert_eq!(edit.tracks.len(), 3);
        if wide == 1 {
            use super::super::{newcomers::verify_mono, original::Original, tree};
            let blank = super::super::export::skeleton(mixed.sample_rate).unwrap();
            let seed = brotools_engine::sha256(&blank);
            let sibling = path.with_file_name("Mixed.ptx");
            let base = Original::blank(&sibling, blank, &sibling.with_extension("brotools"));
            let mut fresh = edit.clone();
            for track in &mut fresh.tracks {
                track.origin = None;
            }
            let mut writer = as_built(|| base.write_export(&fresh, true)).unwrap();
            fs::write(&sibling, &writer.bytes).unwrap();
            let staged = open(&sibling, &Choices::default()).unwrap().session;
            verify_mono(&seed, &writer, &staged).unwrap();
            for (at, wrong) in [(1, origin(Origin::Audio, 1)), (2, origin(Origin::Audio, 2))] {
                let mut changed = staged.clone();
                changed.tracks[at].origin = Some(wrong);
                assert!(verify_mono(&seed, &writer, &changed).is_err());
            }
            writer.reopened.tracks.swap(0, 2);
            assert!(verify_mono(&seed, &writer, &staged).is_err());
            writer.reopened.tracks.swap(0, 2);
            let good = writer.bytes.clone();
            for bad in [1, u16::MAX] {
                let mut tree = tree::Document::read(&good).unwrap();
                let row = tree
                    .table(0x1015)
                    .unwrap()
                    .nodes()
                    .nth(wide)
                    .unwrap()
                    .flat()
                    .unwrap();
                let right = 4 + "Wide".len() + 1 + 4 + 2;
                assert_eq!(&row[right..right + 2], &2u16.to_le_bytes());
                row[right..right + 2].copy_from_slice(&bad.to_le_bytes());
                writer.bytes = tree.write().unwrap();
                // Reusing the left channel is in bounds. Only the final
                // layout check can detect that the right side is lost.
                assert_eq!(Document::decode(&writer.bytes).is_ok(), bad == 1);
                assert!(verify_mono(&seed, &writer, &staged).is_err());
            }
            let mut tree = tree::Document::read(&good).unwrap();
            let lists = tree.table(0x1054).unwrap();
            let short = lists.of(0x1052).take(3).cloned().collect();
            lists.refill(0, 0x1052, short, true).unwrap();
            assert!(tree.write().is_err());
            writer.bytes = tree.anew().unwrap();
            assert!(Document::decode(&writer.bytes).is_err());
            assert!(verify_mono(&seed, &writer, &staged).is_err());
        }
        let mut first = 0;
        for (at, track) in edit.tracks.iter_mut().enumerate() {
            let expected = &mixed.tracks[at];
            let width = if at == wide { 2 } else { 1 };
            let own = if at == wide {
                origin(Origin::Strip, at)
            } else {
                origin(Origin::Audio, first)
            };
            assert_eq!(track.origin, Some(own));
            assert_eq!(track.name, expected.name);
            assert_eq!(track.routing, expected.routing);
            assert_eq!(track.mute, expected.mute);
            assert_eq!(track.props.comments, expected.props.comments);
            assert_eq!(track.pan.unwrap().right.is_some(), at == wide);
            assert_eq!(track.clips.len(), 1);
            let clip = &mut track.clips[0];
            let want = &expected.clips[0];
            assert_eq!(
                (clip.start, clip.offset, clip.frames, clip.fades),
                (want.start, want.offset, want.frames, want.fades)
            );
            assert_eq!(
                doc.tracks[at].channels,
                (first..first + width).collect::<Vec<_>>()
            );
            for p in &doc.playlists[first..first + width] {
                assert_eq!(p.name, track.name);
            }
            first += width;
            clip.start += 250 * (at + 1) as u64;
        }
        let saved = loaded.original.unwrap().rewrite(&edit).unwrap();
        assert!(saved.missing.is_empty(), "{:?}", saved.missing);
        assert_eq!(ids(&saved.bytes), rows);
        let other = path.with_file_name("All moved.ptx");
        fs::write(&other, &saved.bytes).unwrap();
        let again = open(&other, &Choices::default()).unwrap().session;
        assert_eq!(again.tracks, edit.tracks);
        assert!(fs::read(&path).unwrap() == bytes);
        assert!(before == mixed);
    }
    for (folder, label, stereo) in [
        ("Shared strip", "Voice", "Voice"),
        ("Generated side", "Wide · L", "Wide"),
        ("Direct output", "Voice", "Main"),
    ] {
        let mut mixed = mono.clone();
        for track in &mut mixed.tracks {
            track.name = label.into();
        }
        let mut extra = now.tracks[1].clone();
        extra.name = stereo.into();
        mixed.tracks.push(extra);
        let target = dir.path().join(folder);
        let made = as_built(|| export(&mixed, (&project, &MediaPool::default()), &target)).unwrap();
        let changed = format!("its name, which is {label} 2 there");
        assert!(
            made.missing.iter().any(|(_, what)| what.contains(&changed)),
            "{folder} {:?}",
            made.missing
        );
        let there = open(&made.finish().unwrap(), &Choices::default())
            .unwrap()
            .session;
        assert_eq!(there.tracks[0].name, label);
        assert_eq!(there.tracks[1].name, format!("{label} 2"));
        assert_eq!(there.tracks.len(), 3);
        assert!(there.tracks[2].pan.unwrap().right.is_some());
    }
    let mut input = mono.clone();
    input.tracks[0].input = Some(brotools_engine::Input {
        first: 0,
        stereo: false,
    });
    let mut widths = mono.clone();
    widths.tracks[1] = now.tracks[1].clone();
    widths.tracks[1].name = "Voice".into();
    let mut bus = mono.clone();
    bus.tracks.push(Track::auxiliary("Voice".into()));
    bus.tracks[0].routing.output = Some("Voice".into());
    for (name, mixed) in [("Input", input), ("Widths", widths), ("Bus", bus)] {
        let folder = dir.path().join(name);
        let staged =
            as_built(|| export(&mixed, (&project, &MediaPool::default()), &folder)).unwrap();
        assert!(
            staged
                .missing
                .iter()
                .any(|(_, lost)| lost.iter().any(|line| line.contains("Voice 2"))),
            "{name} {:?}",
            staged.missing
        );
        let saved = open(&staged.finish().unwrap(), &Choices::default())
            .unwrap()
            .session;
        assert_ne!(saved.tracks[0].name, saved.tracks[1].name);
        if name == "Bus" {
            assert_eq!(saved.tracks[0].routing.output.as_deref(), Some("Voice"));
            assert!(saved.tracks[2].routing.auxiliary);
            assert_eq!(saved.tracks[2].name, "Voice");
        }
    }
    // The main hardware path in the synthetic blank is called Main.
    for row in &mut mono.tracks {
        row.name = "Main".into();
    }
    let collision = dir.path().join("Hardware");
    let made = as_built(|| export(&mono, (&project, &MediaPool::default()), &collision)).unwrap();
    assert_eq!(made.missing[0].1, ["its name, which is Main 2 there"]);
    let saved = open(&made.finish().unwrap(), &Choices::default()).unwrap();
    assert_eq!(saved.session.tracks[1].name, "Main 2");
    // A duplicate does not get to take a later track's explicit name or output.
    let mut duplicate = now.clone();
    for (track, name) in duplicate.tracks.iter_mut().zip(["Lead", "Lead", "Lead 2"]) {
        track.name = name.into();
    }
    duplicate.tracks[1].routing.output = Some("Room".into());
    duplicate.tracks.push(Track::auxiliary("Room".into()));
    let named = dir.path().join("Names");
    let made = as_built(|| export(&duplicate, (&project, &MediaPool::default()), &named)).unwrap();
    assert_eq!(made.missing.len(), 1, "{:?}", made.missing);
    assert_eq!(made.missing[0].1, ["its name, which is Lead 3 there"]);
    let saved = open(&made.finish().unwrap(), &Choices::default()).unwrap();
    let leads = saved
        .session
        .tracks
        .iter()
        .take(3)
        .map(|t| (t.name.as_str(), t.routing.output.as_deref()));
    assert_eq!(
        leads.collect::<Vec<_>>(),
        [
            ("Lead", None),
            ("Lead 3", Some("Room")),
            ("Lead 2", Some("Verb"))
        ]
    );
    assert_eq!(duplicate.tracks[1].name, "Lead");

    // The first audio track's attempted rename must not shadow the real bus.
    let mut edited = saved.session.clone();
    let mut more = edited.tracks[0].clone();
    more.origin = None;
    more.name = "Double".into();
    more.routing.output = Some("Verb".into());
    edited.tracks[0].name = "Verb".into();
    edited.tracks.push(more);
    let out = saved.original.unwrap().rewrite(&edited).unwrap();
    let added = out.reopened.tracks.iter().find(|t| t.name == "Double");
    assert_eq!(
        added.and_then(|t| t.routing.output.as_deref()),
        Some("Verb"),
        "{:?}",
        out.missing
    );
    assert!(
        out.missing.iter().any(|s| s.contains("name")),
        "{:?}",
        out.missing
    );

    let empty = Session {
        tracks: vec![],
        ..now.clone()
    };
    let e = as_built(|| {
        export(
            &empty,
            (&project, &MediaPool::default()),
            &dir.path().join("Empty"),
        )
    })
    .unwrap();
    let empty = "No audio track goes along, so the new session has an empty one";
    assert_eq!(e.missing, [("Session".to_owned(), vec![empty.to_owned()])]);
    let empty_path = e.finish().unwrap();
    let empty_doc = Document::decode(&fs::read(&empty_path).unwrap()).unwrap();
    assert!(empty_doc.media.is_empty() && empty_doc.clips.is_empty());
    assert_eq!(
        fs::read_dir(empty_path.parent().unwrap().join("Audio Files"))
            .unwrap()
            .count(),
        0
    );

    // Reopening an export invokes the ordinary writer. A model must
    // come from this document and match both the width and depth.
    let record = |path: &Path, channels, bits, fits| {
        use super::recordings::{clip, take};
        let raw = fs::read(path).unwrap();
        let mut opened = open(path, &Choices::default()).unwrap();
        let name = format!("Take-{channels}-{bits}.wav");
        let file = path.parent().unwrap().join("Audio Files").join(&name);
        take(
            &file,
            (channels, bits, hound::SampleFormat::Int),
            opened.session.sample_rate,
            480,
        );
        let mut cut = clip(&name, 960, 0, 480);
        if channels == 1 {
            let right = file.with_file_name("Right.wav");
            take(
                &right,
                (1, bits, hound::SampleFormat::Int),
                opened.session.sample_rate,
                480,
            );
            cut.right = Some(brotools_engine::Side {
                media: "Audio Files/Right.wav".into(),
                sha256: None,
            });
        }
        opened.session.tracks[0].clips.push(cut);
        opened.session.bind_media(&opened.project).unwrap();
        let out = opened.original.unwrap().rewrite(&opened.session).unwrap();
        if fits {
            assert!(out.missing.is_empty(), "{:?}", out.missing);
            check::indexed(&out.bytes).unwrap();
            let copy = path.with_file_name("With Take.ptx");
            fs::write(&copy, &out.bytes).unwrap();
            let again = open(&copy, &Choices::default()).unwrap();
            let cuts = &again.session.tracks[0].clips;
            assert_eq!(cuts.len(), 2);
            assert_eq!(cuts[1].media, Path::new("Audio Files").join(name));
            assert_eq!((cuts[1].start, cuts[1].frames), (960, 480));
        } else {
            let why =
                format!("{name}: new recording, the session has none of the same kind to go by");
            assert!(out.missing.contains(&why), "{:?}", out.missing);
            assert!(out.bytes == raw);
        }
        assert!(fs::read(path).unwrap() == raw);
    };
    // The no-track export has a bus. Give this one an empty audio track.
    let mut blank = now.clone();
    blank.tracks = vec![now.tracks[1].clone()];
    blank.tracks[0].clips.clear();
    blank.tracks[0].pan = Some(Pan {
        left: -1.,
        right: Some(1.),
        center: -3.,
    });
    let blank_path = dir.path().join("Armed");
    let made = as_built(|| export(&blank, (&project, &MediaPool::default()), &blank_path)).unwrap();
    assert_eq!(made.missing, []);
    record(&made.finish().unwrap(), 2, 24, false);

    // A real recording can have the same name and length as an old template.
    for (folder, silent) in [("Short", false), ("Silent", true)] {
        let name = "Blank stereo 24.wav";
        let file = home.join(name);
        let mut w = hound::WavWriter::create(
            &file,
            hound::WavSpec {
                bits_per_sample: 24,
                channels: 2,
                sample_rate: 96_000,
                sample_format: hound::SampleFormat::Int,
            },
        )
        .unwrap();
        for i in 0..480 {
            w.write_sample(if !silent && i == 7 { 2_097_152i32 } else { 0 })
                .unwrap();
            w.write_sample(if !silent && i == 479 {
                -4_194_304i32
            } else {
                0
            })
            .unwrap();
        }
        w.finalize().unwrap();
        let mut short = Session::stems(&project, std::slice::from_ref(&file)).unwrap();
        short.bind_media(&project).unwrap();
        let target = dir.path().join(folder);
        let made = as_built(|| export(&short, (&project, &MediaPool::default()), &target)).unwrap();
        assert_eq!(made.missing, []);
        let path = made.finish().unwrap();
        let raw = fs::read(&path).unwrap();
        check::indexed(&raw).unwrap();
        let doc = Document::decode(&raw).unwrap();
        assert_eq!((doc.media.len(), doc.clips.len()), (1, 2));
        assert_eq!(doc.media[0].name, name);
        assert_eq!(doc.media[0].rate, 96_000);
        assert_eq!(fs::read_dir(target.join("Audio Files")).unwrap().count(), 1);
        assert_eq!(
            fs::read(target.join("Audio Files").join(name)).unwrap(),
            fs::read(&file).unwrap()
        );
        fs::remove_file(file).unwrap();
        let opened = open(&path, &Choices::default()).unwrap();
        let clip = &opened.session.tracks[0].clips[0];
        assert_eq!(clip.media, Path::new("Audio Files").join(name));
        assert_eq!(
            (clip.start, clip.offset, clip.frames, clip.muted),
            (0, 0, 480, false)
        );
        let mut player = opened.session.prepare(&opened.project).unwrap();
        let mut frames = [[1.; 2]; 480];
        player.play();
        player.render(&mut frames);
        let mut expected = [[0.; 2]; 480];
        if !silent {
            expected[7] = [0.25, 0.];
            expected[479] = [0., -0.5];
        }
        assert_eq!(frames, expected);
        record(&path, 2, 24, true);
        record(&path, 1, 24, false);
        record(&path, 2, 16, false);
    }

    // Nothing is ever replaced.
    assert!(export(&now, (&project, &MediaPool::default()), &to).is_err());
    now.sample_rate = 44_100;
    now.tracks.iter_mut().for_each(|t| t.clips.clear());
    let slow = export(
        &now,
        (&project, &MediaPool::default()),
        &dir.path().join("Slow"),
    )
    .unwrap();
    let slow = open(&slow.finish().unwrap(), &Choices::default()).unwrap();
    assert_eq!(
        (slow.session.sample_rate, slow.session.tracks.len()),
        (44_100, 4)
    );

    // A complete audio table is still useful when the notes have an
    // unclaimed playlist. Never guess an instrument from a similar name.
    for extra in [false, true] {
        let mut rows = super::order::several(&[("Mono", 2), ("Keys", 2)]);
        if extra {
            let names = ["Keys", "Bass", "Old notes", "Keys.02"];
            let midi =
                names.map(|name| playlist(0x1057, 0x1056, name, &[At(0, MUSICAL | ORIGIN, PLAIN)]));
            *rows.iter_mut().find(|b| b[7..9] == [0x58, 0x10]).unwrap() = list(0x1058, &midi);
        }
        let raw = document(&rows, 0xc5);
        let song = Song::of(
            raw.clone(),
            &[("Mono.wav", 1, 96_000), ("Wide.wav", 2, 48_000)],
        );
        let open_again = open(&song.dir().join("Song/Song.ptx"), &Choices::default()).unwrap();
        let named = open_again
            .left_out
            .iter()
            .any(|s| s.contains("Old notes (instrument Keys)"));
        assert_eq!(named, !extra, "{:?}", open_again.left_out);
        let tracks = &song.now.tracks;
        let main = tracks.iter().position(|t| t.name == "Mono").unwrap();
        assert_eq!(song.now.playlists(main).len(), 2);
        let spares = tracks
            .iter()
            .filter(|t| matches!(t.name.as_str(), "Old notes" | "Keys.02"))
            .collect::<Vec<_>>();
        assert_eq!(spares.len(), 1 + usize::from(extra));
        assert!(
            spares
                .iter()
                .all(|t| t.mute && t.midi.is_some() && t.take.is_none())
        );
        assert_eq!(song.save(), (raw, vec![]));
    }

    // The other way round, a track comes with its playlists and goes back with them.
    let mut blocks = super::order::several(&[("Mono", 2)]);
    let mut put = |kind: u16, rows: &[Vec<u8>]| {
        let own = blocks.iter_mut().find(|b| b[7..9] == kind.to_le_bytes());
        *own.unwrap() = list(kind, rows);
    };
    let lists = [
        ("Mono", 0, 0),
        ("Wide", 2, 0),
        ("Wide", 3, 0),
        ("Old take", 1, 9_000),
    ];
    let lists = lists.map(|(n, clip, at)| playlist(0x1052, 0x1050, n, &[At(clip, at, PLAIN)]));
    put(0x1054, &lists);
    let rows = [("Mono", &[0][..]), ("Wide", &[1, 2]), ("Old take", &[3])];
    put(0x1015, &rows.map(|(n, channels)| track(n, channels)));
    let raw = document(&blocks, 0xc5);
    let mut song = Song::of(
        raw.clone(),
        &[("Mono.wav", 1, 96_000), ("Wide.wav", 2, 48_000)],
    );
    let main = song
        .now
        .tracks
        .iter()
        .position(|t| t.name == "Mono")
        .unwrap();
    let lists = |s: &Session| {
        let all = s.playlists(main).into_iter();
        all.map(|l| (l.name, l.aside)).collect::<Vec<_>>()
    };
    let is = |name: &str, aside| (name.to_owned(), aside);
    assert_eq!(lists(&song.now), [is("Mono", false), is("Old take", true)]);
    assert_eq!(song.save(), (raw, vec![]));
    // The other one shows now, and the first is moved while it does not.
    let other = song.now.playlists(main)[1].lane;
    song.now.choose_playlist(main, other).unwrap();
    song.now.tracks[other].clips[0].start = 7;
    let (bytes, lost) = song.save();
    // Rows of other playlists keep their names, and that is said.
    assert_eq!(lost, ["Mono: name"]);
    fs::write(song.dir().join("Song/Again.ptx"), bytes).unwrap();
    let again = open(&song.dir().join("Song/Again.ptx"), &Choices::default());
    let again = again.unwrap().session;
    let other = again.playlists(main).iter().find(|l| l.aside).unwrap().lane;
    let starts = [main, other].map(|i| again.tracks[i].clips[0].start);
    assert_eq!(starts, [9_000, 7]);
}

/// Like the guitars of the demo song: crossfades with a curve, and a balance.
#[test]
fn crossfaded_guitars_go_along_in_an_export() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("Own");
    fs::create_dir_all(&home).unwrap();
    wav(&home.join("Guitar.wav"), 1, 60_000);
    let project = home.join("Own.brotools");
    let mut now = Session::stems(&project, &[home.join("Guitar.wav")]).unwrap();
    // Each constant mono recording plays in its own window. Compare the
    // actual signal through the native mixer on both sides of the export.
    let balances = [-1., -0.72, 0., 0.72, 1.];
    let mut mix = now.clone();
    mix.tracks = balances
        .into_iter()
        .enumerate()
        .map(|(n, balance)| {
            let mut track = now.tracks[0].clone();
            track.name = format!("Mic {n}");
            track.balance = balance;
            let mut first = track.clips.remove(0);
            first.start = 960 * n as u64;
            first.frames = 480;
            let mut second = first.clone();
            second.start += 480;
            second.offset = 480;
            second.gain = 0.5;
            track.clips = vec![first, second];
            track
        })
        .collect();
    mix.bind_media(&project).unwrap();
    let render = |session: &Session, path: &Path| {
        let mut player = session.prepare(path).unwrap();
        let mut frames = vec![[0.; 2]; 4800];
        player.play();
        player.render(&mut frames);
        frames
    };
    // Zero bend is exactly linear at every sample, including the outgoing
    // side. The PTX cannot retain the native adjustable shape setting.
    let mut flat = now.clone();
    let guitar = &mut flat.tracks[0];
    guitar.pan = Some(Pan {
        left: 0.,
        right: None,
        center: -3.,
    });
    guitar.clips[0].frames = 2_600;
    let mut second = guitar.clips[0].clone();
    (second.start, second.offset) = (2_199, 3_000);
    guitar.clips.push(second);
    guitar.crossfade(None, FadeShape::Bent(0)).unwrap();
    let first = guitar.clips[0].fades.as_mut().unwrap();
    (first.fade_in, first.in_shape) = (191, FadeShape::Bent(0));
    let last = guitar.clips[1].fades.as_mut().unwrap();
    (last.fade_out, last.out_shape) = (337, FadeShape::Bent(0));
    flat.bind_media(&project).unwrap();
    let before = flat.clone();
    let folder = dir.path().join("Adjustable");
    let made = export(&flat, (&project, &MediaPool::default()), &folder).unwrap();
    let notice = "neutral bend settings on fades. PTX stores straight fades. Save a native session to keep the adjustable shape";
    assert_eq!(
        made.missing,
        [("Guitar".to_owned(), vec![format!("its {notice}")])]
    );
    let file = made.finish().unwrap();
    let bytes = fs::read(&file).unwrap();
    check::indexed(&bytes).unwrap();
    let fresh = open(&file, &Choices::default()).unwrap();
    assert_eq!(
        render(&fresh.session, &fresh.project),
        render(&flat, &project)
    );
    let mut moved = fresh.session.clone();
    for (clip, source) in moved.tracks[0].clips.iter_mut().zip(&flat.tracks[0].clips) {
        let there = clip.fades.unwrap();
        let here = source.fades.unwrap();
        assert_eq!(
            (there.fade_in, there.fade_out),
            (here.fade_in, here.fade_out)
        );
        for at in here.first..here.end {
            assert_eq!(there.level(at), here.level(at));
        }
        clip.start += 80;
        clip.fades = Some(here);
    }
    let base = fresh.original.unwrap();
    let saved = base.rewrite(&moved).unwrap();
    assert_eq!(saved.missing, [format!("Guitar: {notice}")]);
    assert_eq!(saved.edits, 1);
    let after = file.with_file_name("Moved fades.ptx");
    fs::write(&after, &saved.bytes).unwrap();
    let again = open(&after, &Choices::default()).unwrap();
    assert_eq!(again.session.tracks[0].clips[0].start, 80);
    assert_eq!(again.session.tracks[0].clips[1].start, 2_279);
    assert_eq!(
        render(&again.session, &again.project),
        render(&moved, &fresh.project)
    );
    for shape in [FadeShape::Bent(1), FadeShape::Bent(-1), FadeShape::BentS(0)] {
        let mut curved = moved.clone();
        for clip in &mut curved.tracks[0].clips {
            let f = clip.fades.as_mut().unwrap();
            (f.in_shape, f.out_shape) = (shape, shape);
        }
        let refused = base.rewrite(&curved).unwrap();
        assert!(!refused.missing.is_empty());
        assert!(refused.bytes == bytes);
    }
    assert!(flat == before);
    assert!(fs::read(&file).unwrap() == bytes);
    let before = render(&mix, &project);
    let to = dir.path().join("Balances");
    let made = export(&mix, (&project, &MediaPool::default()), &to).unwrap();
    assert_eq!(made.missing, []);
    let reopened = open(&made.finish().unwrap(), &Choices::default()).unwrap();
    let after = render(&reopened.session, &reopened.project);
    for (n, balance) in balances.into_iter().enumerate() {
        let track = &reopened.session.tracks[n];
        if balance == 0. {
            assert!((track.gain - 10f32.powf(3. / 20.)).abs() < 0.001);
        }
        assert_eq!(track.clips.len(), 2);
        assert!((track.clips[1].gain - 0.5).abs() < 0.001);
        for i in 960 * n..960 * (n + 1) {
            let sample = if i % 960 < 480 { 0.25 } else { 0.125 };
            let expected = [1. - balance.max(0.), 1. + balance.min(0.)].map(|g| g * sample);
            assert_eq!(before[i], expected);
            for (actual, original) in after[i].into_iter().zip(before[i]) {
                assert!(
                    (actual - original).abs() < sample * 0.012,
                    "frame {i}: {actual} vs {original}"
                );
            }
        }
    }
    let mut left = now.tracks.remove(0);
    let whole = left.clips.remove(0);
    left.clips.extend(
        [
            (0, 20_000),
            (18_000, 20_000),
            (40_000, 9_000),
            (45_000, 9_000),
        ]
        .map(|(at, frames)| {
            let mut clip = whole.clone();
            (clip.start, clip.offset, clip.frames) = (at, at, frames);
            clip
        }),
    );
    left.crossfade(Some(19_000), FadeShape::EqualPower).unwrap();
    // A silent clip on a higher layer keeps what is under it silent.
    let mut silent = whole.clone();
    (silent.start, silent.offset, silent.frames) = (5_000, 5_000, 3_000);
    (silent.muted, silent.props.layer) = (true, 1);
    left.clips.push(silent);
    (left.name, left.gain, left.balance) = ("Guitar L".into(), 0.82, -0.72);
    let mut right = left.clone();
    (right.name, right.balance) = ("Guitar R".into(), 0.72);
    now.tracks = vec![left, right];
    now.bind_media(&project).unwrap();

    let to = dir.path().join("Song");
    let made = export(&now, (&project, &MediaPool::default()), &to).unwrap();
    let lost = ["Guitar L", "Guitar R"].map(|t| {
        let overlap = "overlaps without a crossfade, where one clip ends and the next begins (2)";
        let curves = "fades with a curve, which are straight there (2)";
        (
            t.to_owned(),
            [curves, overlap].map(|l| format!("its {l}")).to_vec(),
        )
    });
    assert_eq!(made.missing, lost);
    let there = open(&made.finish().unwrap(), &Choices::default());
    let there = there.unwrap().session;
    assert_eq!(there.tracks.len(), 2);
    for (own, track) in now.tracks.iter().zip(&there.tracks) {
        assert_eq!(own.name, track.name);
        let clips = track.clips.iter().map(|c| {
            let fades = c.fades.map_or((0, 0), |f| (f.fade_in, f.fade_out));
            assert_eq!(c.start, c.offset);
            (c.start, c.frames, c.muted, fades)
        });
        let want = [
            (0, 5_000, false, (0, 0)),
            (5_000, 3_000, true, (0, 0)),
            (8_000, 12_000, false, (0, 2_000)),
            (18_000, 20_000, false, (2_000, 0)),
            (40_000, 7_000, false, (0, 0)),
            (47_000, 7_000, false, (0, 0)),
        ];
        assert_eq!(clips.collect::<Vec<_>>(), want);
        // Each side is as loud as the balance made it.
        let sides = track.pan.unwrap().spread()[0].map(|side| side * track.gain);
        let plain = [1. - own.balance.max(0.), 1. + own.balance.min(0.)];
        for (side, plain) in sides.into_iter().zip(plain) {
            assert!(
                (side / (plain * own.gain) - 1.).abs() < 0.02,
                "{side} {plain}"
            );
        }
    }
}

/// Whether the tempos and markers of a real session come out as they are in it, byte
/// for byte, if they are of the kinds that an export has.
pub fn is_laid_out_as_real(raw: &[u8]) {
    use super::super::{container::Container, fresh, tree};
    let c = Container::parse(raw).unwrap();
    let doc = Document::decode(raw).unwrap();
    let own = doc.tempos.iter().map(|t| (t.at as u64, t.bpm));
    let own = own.collect::<Vec<_>>();
    let table = c.read(c.top(0x2028).unwrap().unwrap()).rest();
    let start =
        (own[0].0 as f64 / 960_000. * (60. / own[0].1) * f64::from(doc.rate)).round() as u64;
    assert!(table == fresh::tempo_table(&own, start).unwrap());
    let strips = doc.mixer.as_ref().unwrap().as_ref().unwrap().strips.len();
    let plain = |n: &tree::Node| n.clone().flat().unwrap().clone();
    let mut tree = tree::Document::read(raw).unwrap();
    let mut same = 0;
    // Others are of an older kind, or at musical places.
    let known = |b: &[u8]| b[2..4] == [3, 9] && b.ends_with(&[0; 36]);
    for row in tree.table(0x2030).unwrap().nodes() {
        let real = plain(row);
        if !known(&real) {
            continue;
        }
        let (name, rest) = real[10..].split_at(doc.markers.iter().fold(0, |n, m| {
            let own = m.number == u32::from(u16::from_le_bytes([real[0], real[1]]));
            if own { m.name.len() } else { n }
        }));
        let name = std::str::from_utf8(name).unwrap();
        let at = u64::from_le_bytes(rest[..8].try_into().unwrap());
        let end = real.len();
        let id = real[end - 105..end - 89].try_into().unwrap();
        // The number of its color is ahead of the count of the tracks and their blocks.
        let of = end - 105 - 23 - 17 * strips - 4 - 2;
        let of = i16::from_le_bytes([real[of], real[of + 1]]);
        let color = (of, real[end - 68..end - 61].try_into().unwrap());
        let number = u16::from_le_bytes([real[0], real[1]]);
        assert!(plain(&fresh::marker(number, (name, at), strips, id, color)) == real);
        same += 1;
    }
    println!(
        "{} tempos and {same} markers are laid out as here",
        own.len()
    );
    let found = strips_as_real(raw);
    println!("aux inputs, sends, both lists of paths and views: {found:?}");
    // Other versions have another layout. Where the lists are as here, all of them are.
    if found[2].0 > 0 {
        assert!(found[2..4].iter().all(|f| f.0 == f.1) && found[0].0 > 0);
    }
}

/// How many Aux Inputs, sends, and rows of paths in both lists of a real session come out
/// as they are in it, and how many were looked at. What an Aux Input has for the Edit
/// window is told last.
fn strips_as_real(raw: &[u8]) -> [(usize, usize); 5] {
    use super::super::{
        buses::{self, Bus, Way},
        mixer::Kind,
        tree::{self, Node, Part},
    };
    let plain = |n: &Node| n.clone().flat().unwrap().clone();
    let doc = Document::decode(raw).unwrap();
    let mixer = doc.mixer.as_ref().unwrap().as_ref().unwrap();
    let mut tree = tree::Document::read(raw).unwrap();
    let mut out = [(0, 0); 5];
    let mut count = |n: usize, same: bool| out[n] = (out[n].0 + usize::from(same), out[n].1 + 1);
    let mut names = Vec::new();
    for (n, table, kind) in [(2, 0x1022, 0x1021), (3, 0x2603, 0x2602)] {
        for row in tree
            .table(table)
            .unwrap()
            .nodes()
            .filter(|r| r.kind == kind)
        {
            let b = plain(row);
            let size = u32::from_le_bytes(b[2..6].try_into().unwrap()) as usize;
            let name = String::from_utf8(b[6..6 + size].to_vec()).unwrap();
            let at = 6 + size;
            let sides = u32::from_le_bytes(b[at..at + 4].try_into().unwrap()) as usize;
            let id = at + 4 + 2 * sides + if n == 2 { 11 } else { 12 };
            let id: [u8; 8] = b[id..id + 8].try_into().unwrap();
            if n == 2 {
                names.push((name.clone(), id));
            }
            // A bus with two channels that is no part of another one and has no color.
            let whole = b[at + 4 + 2 * sides..at + 6 + 2 * sides] == [0xff; 2];
            let path = mixer.paths.get(&id).filter(|p| !p.hardware);
            let used = mixer.strips.iter().any(|s| s.input == Some(id));
            let Some(path) = path.filter(|_| b[..2] == [2, 1] && sides == 2 && whole && used)
            else {
                continue;
            };
            let first = path.channels[0];
            let mine = match n {
                2 => buses::listed(&name, &id, first),
                _ => buses::path(&name, &id, first),
            };
            count(n, plain(&mine) == b);
        }
    }
    let bus = |row: u16| {
        let (name, id) = names[usize::from(row)].clone();
        Bus { row, id, name }
    };
    let places = tree.table(0x2624).unwrap().nodes().zip(&mixer.strips);
    for (n, (row, strip)) in (1..).zip(places) {
        if !matches!(strip.kind, Kind::Audio | Kind::Auxiliary) {
            continue;
        }
        let whole = row.clone();
        let body = row.child(0x261b).unwrap();
        let tail = match body.parts.last() {
            Some(Part::Bytes(b)) => b.clone(),
            _ => vec![],
        };
        let mut feeds = body
            .nodes()
            .filter(|n| n.kind == 0x260d)
            .collect::<Vec<_>>();
        for feed in feeds.iter_mut().skip(1) {
            let Ok(to) = feed.child(0x260e) else {
                continue;
            };
            let to = plain(to);
            let row = u16::from_le_bytes([to[0], to[1]]);
            let values = plain(feed.child(0x1029).unwrap());
            // Older sessions number them in another way.
            if usize::from(row) >= names.len() {
                continue;
            }
            let way = Way {
                post: values[0] == 1,
                follows: values[78] == 1,
                stereo: !strip.mono,
                musical: plain(feed.child(0x260a).unwrap())[8] == 1,
            };
            let mut mine = buses::feed(&bus(row), way);
            let mut real = (**feed).clone();
            [&mut mine, &mut real].into_iter().for_each(levels_out);
            count(1, plain(&mine) == plain(&real));
        }
        let kinds = (strip.kind, strip.mono, strip.active, strip.sends.is_empty());
        let (Some(input), (Kind::Auxiliary, false, true, true)) = (strip.input, kinds) else {
            continue;
        };
        let Some(row) = names.iter().position(|n| n.1 == input) else {
            continue;
        };
        let Ok(main) = feeds[0].child(0x260e).map(|n| plain(n)) else {
            continue;
        };
        let main = u16::from_le_bytes([main[0], main[1]]);
        if usize::from(main) >= names.len() {
            continue;
        }
        let input = bus(row as u16);
        let first = u32::from_le_bytes(tail[6..10].try_into().unwrap());
        let ids = 6 + 40 + 9 + 4 + input.name.len() + 4 + 12 + 7 + 9;
        let ids =
            std::array::from_fn(|n| tail[ids + 16 * n..ids + 16 * n + 16].try_into().unwrap());
        let mut mine = buses::aux(
            (&strip.name, &strip.id),
            (n, first),
            &ids,
            [&input, &bus(main)],
        );
        // Inserts, levels, colors and comments are its own.
        let mut real = whole;
        for strip in [&mut mine, &mut real] {
            let body = strip.child(0x261b).unwrap();
            body.child(0x2627).unwrap().parts.truncate(1);
            let feed = body.child(0x260d).unwrap();
            levels_out(feed);
            let view = strip.child(0x200d).unwrap().child(0x200a).unwrap();
            for part in &mut view.child(0x2015).unwrap().parts {
                if let Part::Bytes(b) = part
                    && b.len() > 40
                {
                    let size = u32::from_le_bytes(b[8..12].try_into().unwrap()) as usize;
                    b.splice(8..12 + size, [0; 4]);
                    b[23..25].fill(0);
                }
            }
        }
        for (n, kind) in [(0, 0x261b), (4, 0x200d)] {
            let own = [&mut mine, &mut real].map(|s| plain(s.child(kind).unwrap()));
            count(n, own[0] == own[1]);
        }
    }
    out
}
/// Takes the levels of a feed out, which are written like those of any strip.
fn levels_out(feed: &mut super::super::tree::Node) {
    let rest = |lane: &mut super::super::tree::Node| lane.flat().unwrap().truncate(26);
    feed.nodes().for_each(|n| match n.kind {
        0x1029 => {
            let own = n.head(0).unwrap();
            for at in [1, 5, 13, 41].into_iter().flat_map(|a| [a, a + 86]) {
                own[at..at + 4].fill(0);
            }
        }
        0x260a => rest(n),
        0x260c => n.nodes().for_each(rest),
        _ => {}
    });
}

#[test]
fn tempos_markers_and_moves_go_along_in_an_export() {
    use brotools_engine::{GainPoint, Location, MutePoint, PanPoint, Song, midi::Event};
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("Own");
    fs::create_dir_all(&home).unwrap();
    wav(&home.join("Voice.wav"), 1, 400_000);
    let project = home.join("Own.brotools");
    let mut now = Session::stems(&project, &[home.join("Voice.wav")]).unwrap();
    let mut other = now.tracks[0].clone();
    other.name = "Other".into();
    now.tracks.push(other);
    let sign = |tick, meta, data: &[u8]| Event {
        tick,
        status: 0xff,
        meta: Some(meta),
        data: data.into(),
        was: None,
    };
    now.song = Some(std::sync::Arc::new(Song {
        start: 0,
        ppq: 480,
        events: vec![
            sign(0, 0x51, &[0x09, 0x27, 0xc0]),
            sign(3_840, 0x51, &[0x06, 0xf0, 0x3d]),
            sign(3_840, 0x58, &[3, 2, 24, 8]),
        ],
        spread: vec![],
        was: vec![],
    }));
    let place = |number, name: &str, start| Location {
        number,
        name: name.into(),
        start,
        end: None,
        comments: String::new(),
        general: Default::default(),
    };
    now.locations = vec![place(7, "Refrain é", 234_567), place(2, "Verse", 1)];
    now.locations.push(Location {
        end: Some(900),
        ..place(3, "Loop", 100)
    });
    now.locations[1].comments = "softly".into();
    let gain = |(frame, gain, step)| GainPoint { frame, gain, step };
    let track = &mut now.tracks[0];
    track.gain = 0.7;
    let moves = [(0, 1., false), (48_000, 0.25, true), (96_000, 1., false)];
    track.gain_points = moves.map(gain).to_vec().into();
    let mute = |(frame, mute)| MutePoint { frame, mute };
    let moves = [(0, false), (50_000, true), (60_000, false)];
    track.mute_points = moves.map(mute).to_vec().into();
    track.pan = Some(Pan {
        left: 0.,
        right: None,
        center: -3.,
    });
    let pan = |(frame, left)| PanPoint {
        frame,
        left,
        right: None,
        step: false,
    };
    track.pan_points = [(0, -1.), (100_000, 0.5)].map(pan).to_vec().into();
    now.bind_media(&project).unwrap();

    let to = dir.path().join("Song");
    let made = export(&now, (&project, &MediaPool::default()), &to).unwrap();
    let missing = [
        "Meters",
        "Comments of marker Verse",
        "Memory location Loop, as it has a selection",
    ];
    let missing = missing.map(str::to_owned).to_vec();
    assert_eq!(made.missing, [("Session".to_owned(), missing.clone())]);
    let path = made.finish().unwrap();
    let raw = fs::read(&path).unwrap();
    check::indexed(&raw).unwrap();
    is_laid_out_as_real(&raw);
    let tempos = Document::decode(&raw).unwrap().tempos;
    let tempos = tempos.iter().map(|t| (t.at, (60e6 / t.bpm).round()));
    let want = [(0, 600_000.), (7_680_000, 454_717.)];
    assert_eq!(tempos.collect::<Vec<_>>(), want);
    let there = open(&path, &Choices::default()).unwrap().session;
    let want = [place(2, "Verse", 1), place(7, "Refrain é", 234_567)];
    assert_eq!(there.locations, want);
    let (own, track) = (&now.tracks[0], &there.tracks[0]);
    assert!(lanes::alike(own, track) && lanes::alike_pans(own, track));
    assert!(!track.gain_points.is_empty() && !track.pan_points.is_empty());
    assert!(there.tracks[1].gain_points.is_empty());
    assert_eq!(lanes::switches(own), lanes::switches(track));

    // The lead-in is not an integral number of PTX ticks at this tempo.
    Arc::make_mut(now.song.as_mut().unwrap()).start = 23_456;
    let to = dir.path().join("Lead-in");
    let made = export(&now, (&project, &MediaPool::default()), &to).unwrap();
    assert_eq!(made.missing, [("Session".into(), missing.clone())]);
    let path = made.finish().unwrap();
    let raw = fs::read(&path).unwrap();
    check::indexed(&raw).unwrap();
    is_laid_out_as_real(&raw);
    let doc = Document::decode(&raw).unwrap();
    assert_eq!(doc.song_start, 23_456);
    assert_eq!(
        doc.tempos.iter().map(|t| t.at).collect::<Vec<_>>(),
        [781_867, 8_461_867]
    );
    let there = open(&path, &Choices::default()).unwrap().session;
    let score = brotools_engine::midi::Score::compile(&there).unwrap();
    assert_eq!(score.start(), 23_456);
    assert_eq!(score.tempos(), [(23_456, 600_000), (253_856, 454_717)]);
    assert_eq!(there.locations, want);
    assert_eq!(there.tracks[0].clips[0].start, 0);

    // No independent tempo trailer is known for these rates.
    now.tracks.iter_mut().for_each(|t| t.clips.clear());
    for rate in [44_100, 96_000] {
        now.sample_rate = rate;
        for start in [0, 23_456] {
            Arc::make_mut(now.song.as_mut().unwrap()).start = start;
            let to = dir.path().join(format!("Alternative-{rate}-{start}"));
            let made = export(&now, (&project, &MediaPool::default()), &to).unwrap();
            let notice = made
                .missing
                .iter()
                .flat_map(|(_, v)| v)
                .find(|s| s.starts_with("Tempo map"))
                .unwrap();
            assert!(notice.contains("48 kHz"));
            assert_eq!(notice.contains("song start"), start != 0);
            let there = open(&made.finish().unwrap(), &Choices::default())
                .unwrap()
                .session;
            assert_eq!(there.sample_rate, rate);
            assert_eq!(
                brotools_engine::midi::Score::compile(&there)
                    .unwrap()
                    .start(),
                0
            );
        }
    }
}

#[test]
fn aux_inputs_and_sends_go_along_in_an_export() {
    use brotools_engine::{GainPoint, MutePoint, Send};
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("Own");
    fs::create_dir_all(&home).unwrap();
    wav(&home.join("Voice.wav"), 1, 60_000);
    wav(&home.join("Keys.wav"), 2, 60_000);
    let project = home.join("Own.brotools");
    let files = ["Voice.wav", "Keys.wav"].map(|f| home.join(f));
    let mut now = Session::stems(&project, &files).unwrap();
    let send = |bus: &str, gain| Send {
        bus: bus.into(),
        gain,
        ..Default::default()
    };
    let pan = |left, right| Pan {
        left,
        right,
        center: -3.,
    };
    let points = |all: [(u64, f32); 2]| {
        let all = all.map(|(frame, gain)| GainPoint {
            frame,
            gain,
            step: false,
        });
        Arc::from(all.to_vec())
    };
    let mutes = [(0, false), (30_000, true)].map(|(frame, mute)| MutePoint { frame, mute });
    let voice = &mut now.tracks[0];
    voice.routing.output = Some("Group".into());
    voice.routing.sends = vec![
        send("Hall", 0.5),
        Send {
            pre_fader: true,
            mute: true,
            pan: Some(pan(-0.25, None)),
            ..send("Echo", 0.25)
        },
        Send {
            pre_fader: true,
            ..send("Echo", 0.25)
        },
        send("One side", 1.),
        send("Cinema", 0.4),
    ];
    now.tracks[1].balance = 0.25;
    now.tracks[1].clips[0].gain = 0.75;
    now.tracks[1].routing.sends = vec![Send {
        pan: Some(pan(-0.5, Some(0.75))),
        surround: Some(Box::default()),
        gain_points: points([(0, 1.), (40_000, 0.1)]),
        mute_points: mutes.to_vec().into(),
        ..send("Hall", 0.5)
    }];
    let [mut group, mut hall, mut echo, mut one] =
        ["Group", "Hall", "Echo", "One side"].map(|n| Track::auxiliary(n.into()));
    (group.gain, group.pan) = (0.7, Some(pan(-0.5, Some(0.5))));
    group.gain_points = points([(0, 1.), (50_000, 0.2)]);
    hall.props.folder = Some(brotools_engine::Folder {
        id: 17,
        closed: false,
    });
    hall.routing.output = Some("Group".into());
    hall.routing.sends = vec![send("Echo", 0.3)];
    echo.mute = true;
    one.pan = Some(pan(0., None));
    now.tracks.splice(1..1, [group, hall]);
    // With gains present before assigning identifiers, the reader mistook
    // the end of a bus ID for an extra block inside its Aux Input.
    {
        use super::super::{buses, export, tree};
        let mut tree = tree::Document::read(&export::skeleton(48_000).unwrap()).unwrap();
        tree.behind(0x2511, vec![tree::Node::new(0x2637, 1, vec![0; 4])])
            .unwrap();
        let raw = tree.anew().unwrap();
        let raw =
            super::super::fresh::write_tempos(&raw, &vec![(0, 500_000)], 0, (&home, &project))
                .unwrap();
        let names = ["Group", "Hall", "Echo"].map(|n| (n.to_owned(), true));
        let (bytes, strips, buses) = buses::places(&raw, &names, &now).unwrap();
        assert_eq!(strips.len(), 3);
        check::indexed(&bytes).unwrap();
        let mixer = Document::decode(&bytes).unwrap().mixer.unwrap().unwrap();
        let mut ids = std::collections::BTreeSet::from([buses[0].id]);
        let mut tree = tree::Document::read(&bytes).unwrap();
        let tracks = tree.table(0x2624).unwrap();
        for (n, bus) in strips.into_iter().zip(buses.iter().skip(1)) {
            assert!(ids.insert(bus.id));
            assert_eq!(mixer.strips[n].input, Some(bus.id));
            assert!(mixer.paths.contains_key(&bus.id));
            let body = tracks.nodes().nth(n).unwrap().child(0x261b).unwrap();
            assert!(
                !body.nodes().any(|b| b.kind == 0),
                "unexpected block on {} {:?}",
                bus.name,
                bus.id
            );
        }
    }
    let mut cinema = Track::auxiliary("Cinema".into());
    cinema.routing.wide = Some(brotools_engine::Layout::Five);
    now.tracks.extend([echo, one, cinema]);
    now.bind_media(&project).unwrap();

    let to = dir.path().join("Song");
    let made = export(&now, (&project, &MediaPool::default()), &to).unwrap();
    let missing = [
        ("Voice", vec!["its send to One side", "its send to Cinema"]),
        ("Hall", vec!["its folder. It is an Aux Input there"]),
        (
            "Keys",
            vec!["its surround position of the send to Hall", "its balance"],
        ),
        (
            "One side",
            vec!["the whole track, as it is an Aux Input with one channel"],
        ),
        (
            "Cinema",
            vec!["the whole track, as it is a bus with more than two channels"],
        ),
    ];
    let missing = missing.map(|(track, what)| {
        (
            track.to_owned(),
            what.into_iter().map(str::to_owned).collect::<Vec<_>>(),
        )
    });
    assert_eq!(made.missing, missing);
    let path = made.finish().unwrap();
    let raw = fs::read(&path).unwrap();
    check::indexed(&raw).unwrap();
    // What is written is what real sessions are compared with, but for lanes that move.
    let found = strips_as_real(&raw);
    assert_eq!(found, [(1, 2), (4, 5), (6, 6), (3, 3), (2, 2)]);
    let there = open(&path, &Choices::default()).unwrap().session;
    let names = there.tracks.iter().map(|t| t.name.as_str());
    let want = ["Voice", "Group", "Hall", "Keys", "Echo"];
    assert_eq!(names.collect::<Vec<_>>(), want);
    let track = |name: &str| there.tracks.iter().find(|t| t.name == name).unwrap();
    let outputs = want.map(|n| track(n).routing.output.as_deref());
    assert_eq!(outputs, [Some("Group"), None, Some("Group"), None, None]);
    let own = now.tracks.iter().find(|t| t.name == "Group").unwrap();
    assert!(lanes::alike(own, track("Group")) && track("Echo").mute);
    let near = |a: f32, b: f32| assert!((a - b).abs() < 0.006, "{a} {b}");
    near(track("Group").pan.unwrap().left, -0.5);
    let sends = &track("Voice").routing.sends;
    let flags = |s: &Send| (s.pre_fader, s.mute, s.pan.map(|p| p.left));
    let want = [
        (false, false, None),
        (true, true, Some(-0.25)),
        (true, false, Some(0.)),
    ];
    assert_eq!(sends.iter().map(flags).collect::<Vec<_>>(), want);
    near(sends[0].gain, 0.5);
    // It was on both sides, and a pan in the center makes it quieter.
    near(sends[2].gain, 0.25 * 1.4125);
    near(track("Hall").routing.sends[0].gain, 0.3);
    assert_eq!(now.tracks[3].balance, 0.25);
    assert_eq!(track("Keys").balance, 0.);
    near(track("Keys").clips[0].gain, 0.75);
    near(track("Keys").gain, 1.);
    let send = &track("Keys").routing.sends[0];
    assert!(now.tracks[3].routing.sends[0].surround.is_some());
    assert_eq!(now.tracks[2].kind(), brotools_engine::Kind::RoutingFolder);
    assert_eq!(track("Hall").kind(), brotools_engine::Kind::Auxiliary);
    assert_eq!(send.bus, "Hall");
    assert!(send.surround.is_none());
    near(send.pan.unwrap().right.unwrap(), 0.75);
    assert!(!send.gain_points.is_empty() && send.mute_points.len() == 2);
}

/// Notes at ticks, a clip for each phrase, a fader, a send, and what stays out.
#[test]
fn ringing_notes_keep_their_clip_list_boundaries_and_play_once() {
    use brotools_engine::midi::{Event, MidiTrack, Score};
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("Original");
    fs::create_dir_all(&home).unwrap();
    wav(&home.join("Voice.wav"), 1, 60000);
    let project = home.join("Original.brotools");
    let mut now = Session::stems(&project, &[home.join("Voice.wav")]).unwrap();
    let mut keys = Track::auxiliary("Keys".into());
    keys.routing.auxiliary = false;
    let mut midi = MidiTrack::empty(480, "Keys");
    let events = Arc::make_mut(&mut midi.events);
    let note = |tick, key, velocity| Event {
        tick,
        status: if velocity > 0 { 0x90 } else { 0x80 },
        meta: None,
        data: vec![key, velocity],
        was: None,
    };
    events.splice(
        1..1,
        [
            note(0, 60, 100),
            note(480, 64, 80),
            note(720, 64, 0),
            note(960, 67, 110),
            note(1200, 67, 0),
            note(1440, 60, 0),
        ],
    );
    events.last_mut().unwrap().tick = 1920;
    keys.midi = Some(midi);
    now.tracks.insert(0, keys);
    now.bind_media(&project).unwrap();
    now.show_note_clips(0, true).unwrap();
    now.settle(None).unwrap();
    let before = now.clone();
    now.split(0, 0, 24000).unwrap();
    now.split(0, 1, 48000).unwrap();
    let names = ["First", "Middle", "Last"];
    for (c, name) in now.tracks[0].clips.iter_mut().zip(names) {
        c.props.name = Some(name.into());
    }
    now.settle(Some(&before)).unwrap();
    let original = now.clone();
    let target = dir.path().join("Song");
    let made = export(&now, (&project, &MediaPool::default()), &target).unwrap();
    let missing = made
        .missing
        .iter()
        .flat_map(|(_, items)| items)
        .collect::<Vec<_>>();
    assert!(
        missing
            .iter()
            .any(|m| m.contains("boundaries stored separately") && m.ends_with("(3)")),
        "{missing:?}"
    );
    assert!(!missing.iter().any(|m| m.contains("muted MIDI")));
    let path = made.finish().unwrap();
    let bytes = fs::read(&path).unwrap();
    check::indexed(&bytes).unwrap();
    let doc = Document::decode(&bytes).unwrap();
    let placed = doc
        .midi_playlists
        .iter()
        .flat_map(|p| &p.events)
        .map(|e| e.index)
        .collect::<Vec<_>>();
    assert_eq!(placed.len(), 1);
    assert_eq!(doc.midi_clips.len(), 4);
    for (i, name) in names.iter().enumerate() {
        let n = doc.midi_clips.iter().position(|c| &c.name == name).unwrap();
        assert!(!placed.contains(&n));
        let c = &doc.midi_clips[n];
        assert_eq!(c.ticks, [960000, 960000, 1920000][i]);
        let notes = &doc.notes[c.chunk];
        assert_eq!(notes.len(), 1);
        assert_eq!(
            (notes[0].at, notes[0].key, notes[0].ticks),
            (0, [60, 64, 67][i], [2880000, 480000, 480000][i])
        );
    }
    let reopened = open(&path, &Choices::default()).unwrap().session;
    let heard = |s: &Session| {
        Score::compile(s).unwrap().notes[0]
            .iter()
            .map(|n| (n.key, n.start, n.stop))
            .collect::<Vec<_>>()
    };
    assert_eq!(heard(&now), heard(&reopened));
    assert_eq!(now, original);
}

#[test]
fn instrument_tracks_go_along_in_an_export() {
    use brotools_engine::{Send, midi::Event};
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("Own");
    fs::create_dir_all(&home).unwrap();
    wav(&home.join("Voice.wav"), 1, 60_000);
    let project = home.join("Own.brotools");
    let mut now = Session::stems(&project, &[home.join("Voice.wav")]).unwrap();
    let event = |tick, status, data: &[u8]| Event {
        tick,
        status,
        meta: None,
        data: data.to_vec(),
        was: None,
    };
    let end = Event {
        meta: Some(0x2f),
        ..event(3_840, 0xff, &[])
    };
    let events = vec![
        event(0, 0xb0, &[64, 127]),
        // Key and velocity look like the start of a block.
        event(480, 0x90, &[90, 90]),
        event(600, 0x90, &[64, 100]),
        event(960, 0x80, &[90, 64]),
        event(1_200, 0xb0, &[64, 0]),
        event(1_441, 0x80, &[64, 0]),
        event(1_920, 0x90, &[60, 1]),
        event(2_880, 0x80, &[60, 127]),
        end,
    ];
    let mut keys = Track::auxiliary("Keys".into());
    keys.routing.auxiliary = false;
    keys.midi = Some(brotools_engine::midi::MidiTrack {
        patch: Default::default(),
        format: 1,
        ppq: 480,
        events: Arc::new(events),
    });
    (keys.gain, keys.mute) = (0.5011872, true);
    keys.routing.output = Some("Hall".into());
    keys.routing.sends = vec![Send {
        bus: "Hall".into(),
        gain: 0.5011872,
        ..Default::default()
    }];
    now.tracks.insert(0, keys);
    now.tracks.push(Track::auxiliary("Hall".into()));
    now.bind_media(&project).unwrap();
    // A name-addressed Instrument stays unique beside audio tracks.
    let mut shared = now.clone();
    shared.tracks[1].name = "Keys".into();
    let target = dir.path().join("Shared Instrument");
    let made = as_built(|| export(&shared, (&project, &MediaPool::default()), &target)).unwrap();
    assert!(
        made.missing
            .iter()
            .any(|(_, lost)| lost.iter().any(|line| line.contains("Keys 2"))),
        "{:?}",
        made.missing
    );
    let saved = open(&made.finish().unwrap(), &Choices::default())
        .unwrap()
        .session;
    assert_eq!(saved.tracks[0].name, "Keys");
    assert!(saved.tracks[0].midi.is_some());
    assert_eq!(saved.tracks[1].name, "Keys 2");
    assert!(saved.tracks[1].midi.is_none());
    // Existing separate clips and one safely divided phrase must reopen
    // identically. A held pedal or crossing note prevents separation.
    for (label, split, held, rings) in [
        ("Separate controllers", true, false, false),
        ("One controller list", false, false, false),
        ("Held pedal", true, true, false),
        ("Joined controllers", true, false, true),
    ] {
        let mut both = now.clone();
        let events = Arc::make_mut(&mut both.tracks[0].midi.as_mut().unwrap().events);
        events.insert(7, event(2400, 0xb0, &[1, 32]));
        if rings {
            let mut off = events.remove(5);
            off.tick = 2160;
            events.insert(6, off);
        }
        if held {
            events.remove(4);
        }
        if split {
            both.show_note_clips(0, true).unwrap();
            both.settle(None).unwrap();
            let before = both.clone();
            both.split(0, 0, 96_000).unwrap();
            both.settle(Some(&before)).unwrap();
            let (_, ranges) = both.as_played().unwrap();
            assert_eq!(ranges[0][0].1.end, 1920);
            assert_eq!(ranges[0][1].1.start, 1920);
        }
        let original = both.clone();
        let selected = dir.path().join(label);
        let made = export(&both, (&project, &MediaPool::default()), &selected).unwrap();
        let warnings = made.missing.iter().flat_map(|(_, messages)| messages);
        let wheel = !held && !rings;
        assert_eq!(
            warnings
                .clone()
                .any(|s| s.contains("extra MIDI clip boundaries")),
            !split
        );
        assert!(
            !warnings
                .clone()
                .any(|s| s.contains("notes that sound for another time"))
        );
        assert_eq!(
            warnings
                .clone()
                .any(|s| s.contains("edges between MIDI clips")),
            rings
        );
        assert_eq!(
            warnings
                .clone()
                .any(|s| s.contains("modulation wheel for the track")),
            !wheel,
            "{:?}",
            made.missing
        );
        assert!(!warnings.clone().any(|s| s.contains("moves of controllers")));
        assert_eq!(
            warnings
                .clone()
                .any(|s| s.contains("sustain pedal, which goes up")),
            held
        );
        let path = made.finish().unwrap();
        let raw = fs::read(&path).unwrap();
        check::indexed(&raw).unwrap();
        let doc = Document::decode(&raw).unwrap();
        assert!(
            doc.controls.iter().all(|list| list.odd.is_empty()
                && list.moves.windows(2).all(|w| w[0].number == w[1].number))
        );
        if !split {
            assert_eq!(doc.midi_playlists[0].events.len(), 2);
            assert_eq!(doc.midi_clips[0].ticks, 1920 * 2000);
        }
        let again = open(&path, &Choices::default()).unwrap().session;
        let midi = again.tracks[0].midi.as_ref().unwrap();
        let releases = midi
            .events
            .iter()
            .filter(|e| e.status >> 4 == 8)
            .map(|e| (e.data[0], e.data[1]))
            .collect::<Vec<_>>();
        assert_eq!(releases, [(90, 64), (64, 0), (60, 127)]);
        let changes = midi
            .events
            .iter()
            .filter(|e| e.status == 0xb0)
            .map(|e| (e.tick, e.data[0], e.data[1]))
            .collect::<Vec<_>>();
        let release = if held { 256_000 } else { 80_000 };
        let mut expected = vec![(0, 64, 127), (release, 64, 0)];
        if wheel {
            expected.push((160_000, 1, 32));
        }
        assert_eq!(changes, expected, "{label}");
        assert_eq!(both, original);
    }
    // One controller switch is safe before the last note rings into a
    // second window. Keep the visible trim and the full release separately.
    for (label, name, conflict) in [
        ("Mixed ringing copy", "Cross".to_owned(), false),
        ("Long ringing copy", "X".repeat(254), false),
        ("Unsafe later handoff", "Cross".to_owned(), true),
    ] {
        let mut song = now.clone();
        let events = Arc::make_mut(&mut song.tracks[0].midi.as_mut().unwrap().events);
        events.insert(7, event(2400, 0xb0, &[1, 32]));
        events.insert(9, event(3000, 0x90, &[53, 70]));
        events.insert(10, event(3300, 0x80, &[53, 120]));
        if conflict {
            events.insert(9, event(2940, 0xb0, &[64, 0]));
        }
        song.show_note_clips(0, true).unwrap();
        song.settle(None).unwrap();
        let before = song.clone();
        song.split(0, 0, 132_000).unwrap();
        song.tracks[0].clips[0].props.name = Some(name.clone());
        song.tracks[0].clips[1].props.name = Some("Tail".into());
        song.settle(Some(&before)).unwrap();
        let original = song.clone();
        let made = export(
            &song,
            (&project, &MediaPool::default()),
            &dir.path().join(label),
        )
        .unwrap();
        let warnings = made.missing.iter().flat_map(|(_, w)| w);
        let keep = !conflict && name == "Cross";
        assert_eq!(
            warnings
                .clone()
                .any(|s| s.contains("modulation wheel for the track")),
            !keep,
            "{:?}",
            made.missing
        );
        assert_eq!(
            warnings
                .clone()
                .any(|s| s.contains("extra Clip List boundaries in ringing") && s.ends_with("(1)")),
            keep
        );
        assert_eq!(
            warnings
                .clone()
                .any(|s| s.contains("extra MIDI clip boundaries")),
            keep
        );
        assert!(!warnings.clone().any(|s| s.contains("moves of controllers")
            || s.contains("notes that sound for another time")));
        let path = made.finish().unwrap();
        let bytes = fs::read(&path).unwrap();
        check::indexed(&bytes).unwrap();
        let doc = Document::decode(&bytes).unwrap();
        let placed = &doc.midi_playlists[0].events;
        assert_eq!(placed.len(), if keep { 2 } else { 1 });
        let copies = doc
            .midi_clips
            .iter()
            .enumerate()
            .filter(|(n, _)| placed.iter().all(|p| p.index != *n))
            .map(|(_, c)| c)
            .collect::<Vec<_>>();
        assert_eq!(copies.len(), if keep { 3 } else { 2 });
        assert_eq!(copies[0].name, name);
        assert_eq!(
            copies[0].ticks,
            if keep { 1920 * 2000 } else { 2640 * 2000 }
        );
        let tail = copies.last().unwrap();
        assert_eq!(tail.name, "Tail");
        assert_eq!(tail.ticks, (3840 - 2640) * 2000);
        if keep {
            let later = copies[1];
            assert_eq!(later.name, "Cross-02");
            assert_eq!(later.ticks, (2640 - 1920) * 2000);
            let notes = &doc.notes[later.chunk];
            assert_eq!(notes.len(), 1);
            assert_eq!(
                (notes[0].at, notes[0].ticks, notes[0].release),
                (0, 960 * 2000, 127)
            );
            let moves = &doc.controls[later.chunk].moves;
            assert_eq!(moves.len(), 1);
            assert_eq!(
                (moves[0].at, moves[0].number, moves[0].value),
                (480 * 2000, 1, 32)
            );
        }
        let back = open(&path, &Choices::default()).unwrap().session;
        let events = &back.tracks[0].midi.as_ref().unwrap().events;
        let expected = original.tracks[0]
            .midi
            .as_ref()
            .unwrap()
            .events
            .iter()
            .filter(|e| e.meta.is_none() && (keep || e.status != 0xb0 || e.data[0] != 1))
            .map(|e| ((e.tick * 32000 + 240) / 480, e.status, &e.data))
            .collect::<Vec<_>>();
        let actual = events
            .iter()
            .filter(|e| e.meta.is_none())
            .map(|e| (e.tick, e.status, &e.data))
            .collect::<Vec<_>>();
        assert_eq!(actual, expected, "{label}");
        assert_eq!(song, original);
    }
    // A second switch needs a wheel reset and a rest or a new attack. A late
    // conflict must undo the first planned cut and drop the entire wheel.
    for (label, reset, up, before) in [
        ("Three runs", true, 3300, false),
        ("Before the next attack", true, 3000, false),
        ("On the key release", true, 2880, false),
        ("Ahead of the same tick release", true, 2880, true),
        ("Just before release", true, 2877, false),
        ("Wheel still raised at release", false, 2880, false),
        ("Under a ringing key", true, 2820, false),
        ("Raised wheel", false, 3300, false),
        ("Same tick", true, 2460, false),
    ] {
        let mut song = now.clone();
        let events = Arc::make_mut(&mut song.tracks[0].midi.as_mut().unwrap().events);
        events.extend([
            event(2400, 0xb0, &[1, 32]),
            event(3120, 0x90, &[53, 70]),
            event(3360, 0x80, &[53, 120]),
        ]);
        let pedal = event(up, 0xb0, &[64, 0]);
        if before {
            events.insert(7, pedal);
        } else {
            events.push(pedal);
        }
        if reset {
            events.push(event(2460, 0xb0, &[1, 0]));
        }
        events.sort_by_key(|e| e.tick);
        let own = song.clone();
        let made = export(
            &song,
            (&project, &MediaPool::default()),
            &dir.path().join(label),
        )
        .unwrap();
        let saved = reset && up >= 2880 && !before;
        let warnings = made.missing.iter().flat_map(|(_, w)| w);
        assert_eq!(
            warnings
                .clone()
                .any(|s| s.contains("modulation wheel for the track")),
            !saved
        );
        assert_eq!(
            warnings
                .clone()
                .any(|s| s.contains("extra MIDI clip boundaries") && s.contains("(2)")),
            saved
        );
        assert!(!warnings.clone().any(|s| s.contains("moves of controllers")
            || s.contains("notes that sound for another time")));
        let path = made.finish().unwrap();
        let raw = fs::read(&path).unwrap();
        check::indexed(&raw).unwrap();
        let doc = Document::decode(&raw).unwrap();
        assert_eq!(
            doc.midi_playlists[0].events.len(),
            if saved { 3 } else { 1 }
        );
        assert!(
            doc.controls.iter().all(|list| list.odd.is_empty()
                && list.moves.windows(2).all(|w| w[0].number == w[1].number))
        );
        if saved && up == 2880 {
            let second = &doc.midi_clips[1];
            assert_eq!(second.ticks, 960 * 2000);
            let last = &doc.midi_clips[2];
            assert_eq!(doc.controls[last.chunk].moves[0].at, 0);
            assert_eq!(doc.notes[last.chunk][0].at, 240 * 2000);
        }
        if saved && up == 3300 {
            // Cut at the next attack. The pedal move is inside that new
            // note, well after the preceding key was released at 2880.
            let previous = &doc.midi_clips[1];
            assert_eq!(previous.ticks, (3120 - 1920) * 2000);
            let note = &doc.notes[previous.chunk][0];
            assert_eq!(
                (note.at, note.key, note.ticks, note.release),
                (0, 60, 960 * 2000, 127)
            );
            let last = &doc.midi_clips[2];
            let note = &doc.notes[last.chunk][0];
            assert_eq!(
                (note.at, note.key, note.ticks, note.release),
                (0, 53, 240 * 2000, 120)
            );
            assert_eq!(doc.controls[last.chunk].moves[0].at, 180 * 2000);
        }
        if saved && up == 3000 {
            let last = &doc.midi_clips[2];
            let note = &doc.notes[last.chunk][0];
            assert_eq!(doc.controls[last.chunk].moves[0].at, 0);
            assert_eq!(
                (note.at, note.ticks, note.release),
                (120 * 2000, 240 * 2000, 120)
            );
        }
        let reopened = open(&path, &Choices::default()).unwrap().session;
        let midi = reopened.tracks[0].midi.as_ref().unwrap();
        let controllers = midi
            .events
            .iter()
            .filter(|e| e.status == 0xb0)
            .map(|e| (e.tick, e.data[0], e.data[1]))
            .collect::<Vec<_>>();
        let mut expected = vec![(0, 64, 127), (80000, 64, 0)];
        if saved {
            expected.extend([(160000, 1, 32), (164000, 1, 0)]);
        }
        expected.push((up * 32000 / 480 - u64::from(before), 64, 0));
        assert_eq!(controllers, expected, "{label}");
        if saved {
            let expected = own.tracks[0]
                .midi
                .as_ref()
                .unwrap()
                .events
                .iter()
                .filter(|e| e.meta.is_none())
                .map(|e| ((e.tick * 32000 + 240) / 480, e.status, &e.data))
                .collect::<Vec<_>>();
            let actual = midi
                .events
                .iter()
                .filter(|e| e.meta.is_none())
                .map(|e| (e.tick, e.status, &e.data))
                .collect::<Vec<_>>();
            assert_eq!(actual, expected, "{label}");
        }
        assert!(
            midi.events
                .iter()
                .any(|e| e.tick == 208000 && e.status == 0x90 && e.data == [53, 70])
        );
        assert!(
            midi.events
                .iter()
                .any(|e| e.tick == 224000 && e.status == 0x80 && e.data == [53, 120])
        );
        assert_eq!(song, own);
    }
    // A muted window is independent of the audible playlist. Store both
    // runs only when every switch has a safe cut, even the last one.
    for (label, held, late, early) in [
        ("Muted runs", false, false, false),
        ("Muted pickup", false, false, true),
        ("Muted held", true, false, false),
        ("Muted late conflict", false, true, false),
        ("Muted no intervening attack", false, true, true),
    ] {
        let mut song = now.clone();
        let events = Arc::make_mut(&mut song.tracks[0].midi.as_mut().unwrap().events);
        let wheel = if early { 1680 } else { 2400 };
        events.push(event(wheel, 0xb0, &[1, 32]));
        if held {
            events.remove(4);
        }
        if late {
            events.push(event(wheel + 60, 0xb0, &[1, 0]));
            events.push(event(wheel + 120, 0xb0, &[64, 0]));
        }
        events.sort_by_key(|e| e.tick);
        song.show_note_clips(0, true).unwrap();
        song.settle_note_clips(None).unwrap();
        let clip = &mut song.tracks[0].clips[0];
        clip.muted = true;
        clip.props.name = Some("Quiet".into());
        let original = song.clone();
        let made = export(
            &song,
            (&project, &MediaPool::default()),
            &dir.path().join(label),
        )
        .unwrap();
        let warnings = made.missing.iter().flat_map(|(_, w)| w);
        let kept = !held && !late;
        assert_eq!(
            warnings
                .clone()
                .any(|s| s.contains("extra Clip List boundaries") && s.contains("(1)")),
            kept
        );
        assert_eq!(
            warnings
                .clone()
                .any(|s| s.contains("muted MIDI clip placements") && s.contains("(1)")),
            kept
        );
        assert_eq!(
            warnings
                .clone()
                .any(|s| s.contains("cannot be separated safely")),
            !kept
        );
        let path = made.finish().unwrap();
        let raw = fs::read(&path).unwrap();
        check::indexed(&raw).unwrap();
        let doc = Document::decode(&raw).unwrap();
        assert!(doc.midi_playlists.iter().all(|p| p.events.is_empty()));
        let copies = &doc.midi_clips;
        if kept {
            assert_eq!(copies.len(), 2);
            assert_eq!((&*copies[0].name, &*copies[1].name), ("Quiet", "Quiet-02"));
            let cut = wheel.min(1920);
            assert_eq!(copies[0].ticks, cut * 2000);
            let first = copies[0].chunk;
            let second = copies[1].chunk;
            let moves = |i: usize| {
                doc.controls[i]
                    .moves
                    .iter()
                    .map(|c| (c.at, c.number, c.value))
                    .collect::<Vec<_>>()
            };
            assert_eq!(moves(first), [(0, 64, 127), (1200 * 2000, 64, 0)]);
            assert_eq!(moves(second), [(((wheel - cut) * 2000) as i64, 1, 32)]);
            assert_eq!(doc.notes[first].len(), 2);
            assert_eq!(doc.notes[second].len(), 1);
            let note = &doc.notes[second][0];
            assert_eq!(
                (note.at, note.key, note.ticks, note.release),
                (((1920 - cut) * 2000) as i64, 60, 960 * 2000, 127)
            );
        } else {
            assert!(copies.is_empty());
        }
        let reopened = open(&path, &Choices::default()).unwrap().session;
        assert!(
            reopened.tracks[0]
                .midi
                .as_ref()
                .unwrap()
                .events
                .iter()
                .all(|e| e.meta.is_some())
        );
        assert_eq!(song, original);
    }
    // Never expose a separately muted note by copying its parent as a plain clip.
    let mut hidden = now.clone();
    let events = &mut hidden.tracks[0].midi.as_mut().unwrap().events;
    Arc::make_mut(events)[6].was = Some(Box::new(brotools_engine::midi::Played {
        muted: true,
        ..Default::default()
    }));
    hidden.show_note_clips(0, true).unwrap();
    hidden.settle_note_clips(None).unwrap();
    hidden.tracks[0].clips[0].muted = true;
    let target = dir.path().join("Individually muted");
    let made = export(&hidden, (&project, &MediaPool::default()), &target).unwrap();
    assert!(
        made.missing
            .iter()
            .flat_map(|(_, v)| v)
            .any(|s| s.contains("individually muted notes"))
    );
    let doc = Document::decode(&fs::read(made.finish().unwrap()).unwrap()).unwrap();
    assert!(doc.notes.iter().flatten().all(|note| note.key != 60));

    // The last note is under a muted clip, which the view of the notes does not change.
    now.show_note_clips(0, true).unwrap();
    now.settle_note_clips(None).unwrap();
    let whole = now.tracks[0].clips.clone();
    now.split(0, 0, 96_000).unwrap();
    let mut upper = now.tracks[0].clips.pop().unwrap();
    (upper.muted, upper.props.layer) = (true, 1);
    upper.props.name = Some("Muted take".into());
    now.tracks[0].clips = [whole, vec![upper]].concat();
    now.show_note_clips(0, false).unwrap();

    let to = dir.path().join("Song");
    let made = as_built(|| export(&now, (&project, &MediaPool::default()), &to)).unwrap();
    let lost = [
        "its instrument. It is silent there until you insert one",
        "its muted MIDI clip placements and mute states. These clips are in the Clip List only (1)",
    ];
    assert_eq!(
        made.missing,
        [("Keys".to_owned(), lost.map(String::from).to_vec())]
    );
    let path = made.finish().unwrap();
    check::indexed(&fs::read(&path).unwrap()).unwrap();
    let there = open(&path, &Choices::default()).unwrap().session;
    let doc = Document::decode(&fs::read(&path).unwrap()).unwrap();
    let index = doc
        .midi_clips
        .iter()
        .position(|c| c.name == "Muted take")
        .unwrap();
    let held = &doc.midi_clips[index];
    assert!(
        doc.midi_playlists
            .iter()
            .flat_map(|p| &p.events)
            .all(|e| e.index != index)
    );
    let saved = &doc.notes[held.chunk];
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].release, 127);
    assert_eq!(
        (saved[0].key, saved[0].velocity, saved[0].at, saved[0].ticks),
        (60, 1, 0, 1_920_000)
    );
    assert!(now.tracks[0].clips.last().unwrap().muted);
    let names = there.tracks.iter().map(|t| t.name.as_str());
    assert_eq!(names.collect::<Vec<_>>(), ["Keys", "Voice", "Hall"]);
    let keys = &there.tracks[0];
    assert!(keys.mute && (keys.gain - 0.5011872).abs() < 1e-4);
    assert_eq!(keys.routing.output.as_deref(), Some("Hall"));
    assert_eq!(keys.routing.sends.len(), 1);
    let midi = keys.midi.as_ref().unwrap();
    let notes = midi.events.iter().filter(|e| e.meta.is_none());
    // Opening has 32,000 ticks to a quarter note, and the pedal comes along.
    let notes = notes.map(|e| (e.tick * 480, e.status >> 4, e.data[0], e.data[1]));
    let q = 32_000;
    assert_eq!(
        notes.collect::<Vec<_>>(),
        [
            (0, 11, 64, 127),
            (480 * q, 9, 90, 90),
            (600 * q, 9, 64, 100),
            (960 * q, 8, 90, 64),
            (1_200 * q, 11, 64, 0),
            (1_441 * q + 160, 8, 64, 0),
        ]
    );
    // At a steady 120 BPM there is no synthetic conductor to carry the anchor.
    now.tracks[0].clips.clear();
    now.song = Some(Arc::new(brotools_engine::Song {
        start: 24_001,
        ppq: 480,
        events: vec![],
        spread: vec![],
        was: vec![],
    }));
    let to = dir.path().join("Offset");
    let made = as_built(|| export(&now, (&project, &MediaPool::default()), &to)).unwrap();
    assert!(!made.missing.iter().any(|(owner, _)| owner == "Session"));
    let path = made.finish().unwrap();
    let raw = fs::read(&path).unwrap();
    let doc = Document::decode(&raw).unwrap();
    assert_eq!(doc.song_start, 24_001);
    assert_eq!(doc.song_tick(), 960_040);
    assert_eq!(
        doc.midi_playlists[0].events[0].at,
        super::super::document::Position::Ticks(960_040)
    );
    let there = open(&path, &Choices::default()).unwrap().session;
    let score = brotools_engine::midi::Score::compile(&there).unwrap();
    assert_eq!(score.start(), 24_001);
    let events = &there.tracks[0].midi.as_ref().unwrap().events;
    let onset = events.iter().find(|e| e.status >> 4 == 9).unwrap();
    assert_eq!(score.frame_at_tick(onset.tick).unwrap(), 48_001);
    let pedal = events.iter().find(|e| e.status >> 4 == 11).unwrap();
    assert_eq!(score.frame_at_tick(pedal.tick).unwrap(), 24_001);
    let too_late = super::super::MAX_FRAME + 2;
    for (tick, sample, unusual) in [(too_late * 40, too_late, false), (960_040, 24_001, true)] {
        let mut tree = super::super::tree::Document::read(&raw).unwrap();
        let mut table = super::super::fresh::tempo_table(&[(tick, 120.)], sample).unwrap();
        if unusual {
            let at = table.windows(5).position(|w| w == b"TMS\x01\0").unwrap();
            table[at + 10] = 2;
        }
        *tree.table(0x2028).unwrap().flat().unwrap() = table;
        let decoded = Document::decode(&tree.write().unwrap()).unwrap();
        assert_eq!((decoded.first_tempo_sample, decoded.song_start), (0, 0));
    }
    let mut changing = now.clone();
    let tempo = |tick, micros: u32| Event {
        meta: Some(0x51),
        ..event(tick, 0xff, &micros.to_be_bytes()[1..])
    };
    Arc::make_mut(changing.song.as_mut().unwrap()).events = vec![
        tempo(0, 500_000),
        tempo(720, 750_000),
        tempo(1_440, 400_000),
    ];
    let to = dir.path().join("TempoChanges");
    let made = as_built(|| export(&changing, (&project, &MediaPool::default()), &to)).unwrap();
    assert!(
        !made.missing.iter().any(|(owner, issues)| owner == "Session"
            || (owner == "Keys" && issues.iter().any(|s| !s.starts_with("its instrument.")))),
        "{:?}",
        made.missing
    );
    let back = open(&made.finish().unwrap(), &Choices::default())
        .unwrap()
        .session;
    let timed = |session: &Session| {
        let score = brotools_engine::midi::Score::compile(session).unwrap();
        let track = session.tracks.iter().find(|t| t.name == "Keys").unwrap();
        track
            .midi
            .as_ref()
            .unwrap()
            .events
            .iter()
            .filter(|e| e.meta.is_none())
            .map(|e| {
                (
                    score.frame_at_tick(e.tick).unwrap(),
                    e.status,
                    e.data.clone(),
                )
            })
            .collect::<Vec<_>>()
    };
    let expected = timed(&changing);
    assert_eq!(expected.len(), 8);
    assert_eq!(timed(&back), expected);
    // A placement before the first bar cannot be represented by unsigned
    // song ticks. Preserve its absolute time, including the opening pedal.
    for (label, tick, sample) in [
        ("Pickup", 2_880_000, 72_000),
        ("Inconsistent", 960_040, 24_100),
    ] {
        let mut tree = super::super::tree::Document::read(&raw).unwrap();
        let table = super::super::fresh::tempo_table(&[(tick, 120.)], sample).unwrap();
        *tree.table(0x2028).unwrap().flat().unwrap() = table;
        let file = path.with_file_name(format!("{label}.ptx"));
        fs::write(&file, tree.write().unwrap()).unwrap();
        let metadata = inspect(&file).unwrap();
        assert_eq!(
            metadata["first_tempo_sample"],
            if label == "Pickup" { sample } else { 0 }
        );
        assert_eq!(metadata["song_start_sample"], 0);
        let opened = open(&file, &Choices::default()).unwrap();
        assert!(
            opened
                .left_out
                .iter()
                .any(|s| s.contains("Song start left"))
        );
        let there = opened.session;
        let score = brotools_engine::midi::Score::compile(&there).unwrap();
        assert_eq!(score.start(), 0);
        let events = &there.tracks[0].midi.as_ref().unwrap().events;
        let pedal = events.iter().find(|e| e.status >> 4 == 11).unwrap();
        assert_eq!(score.frame_at_tick(pedal.tick).unwrap(), 24_001);
    }
    // No rate-dependent tempo table is needed for a redundant map.
    let mut steady = now.clone();
    steady.tracks[1].clips.clear();
    let song = Arc::make_mut(steady.song.as_mut().unwrap());
    song.start = 0;
    song.events = vec![tempo(0, 500_000), tempo(720, 500_000), tempo(1440, 500_000)];
    let events = Arc::make_mut(&mut steady.tracks[0].midi.as_mut().unwrap().events);
    events[5].tick = 1440;
    events.last_mut().unwrap().tick = 2880;
    for rate in [44_100, 96_000] {
        steady.sample_rate = rate;
        let target = dir.path().join(format!("Default{rate}"));
        let made =
            as_built(|| export(&steady, (&project, &MediaPool::default()), &target)).unwrap();
        assert!(
            made.missing.iter().any(|(name, issues)| name == "Session"
                && issues.iter().any(|s| s.contains("Repeated 120 BPM"))),
            "{:?}",
            made.missing
        );
        let path = made.finish().unwrap();
        let table = |raw: &[u8]| {
            super::super::tree::Document::read(raw)
                .unwrap()
                .table(0x2028)
                .unwrap()
                .flat()
                .unwrap()
                .clone()
        };
        let raw = fs::read(&path).unwrap();
        assert_eq!(
            table(&raw),
            table(&super::super::export::skeleton(rate).unwrap())
        );
        let doc = Document::decode(&raw).unwrap();
        assert_eq!(doc.tempos.len(), 1);
        assert_eq!((doc.tempos[0].at, doc.tempos[0].bpm), (0, 120.));
        let back = open(&path, &Choices::default()).unwrap().session;
        assert_eq!(back.sample_rate, rate);
        assert_eq!(timed(&back), timed(&steady));
        let clock = brotools_engine::midi::Score::compile(&back).unwrap();
        let keys = back.tracks.iter().find(|t| t.name == "Keys").unwrap();
        let end = keys.midi.as_ref().unwrap().events.last().unwrap();
        assert_eq!(clock.frame_at_tick(end.tick).unwrap(), 3 * u64::from(rate));
        assert_eq!(clock.tempo_events(), [(0, 0, 500_000)]);
    }
    for reason in [
        "late start",
        "late point",
        "different tempo",
        "continuous",
        "long end",
        "off grid",
    ] {
        let mut refused = steady.clone();
        let events = Arc::make_mut(&mut refused.tracks[0].midi.as_mut().unwrap().events);
        match reason {
            "late start" => Arc::make_mut(refused.song.as_mut().unwrap()).start = 1,
            "late point" => Arc::make_mut(refused.song.as_mut().unwrap()).events[0].tick = 1,
            "long end" => events.last_mut().unwrap().tick += 3,
            "off grid" => events[5].tick += 1,
            _ => {
                Arc::make_mut(refused.song.as_mut().unwrap()).events[1] = tempo(720, 750_000);
                if reason == "continuous" {
                    refused.connect_tempo(0, true).unwrap();
                }
            }
        }
        let target = dir.path().join(reason);
        let made = export(&refused, (&project, &MediaPool::default()), &target).unwrap();
        assert!(made.missing.iter().any(|(name, _)| name == "Keys"));
        if reason == "late point" {
            assert!(made.missing.iter().any(|(name, issues)| {
                name == "Session"
                    && issues
                        .iter()
                        .any(|s| s.contains("first tempo point is after tick zero"))
            }));
        }
        if reason == "late start" {
            assert!(made.missing.iter().any(|(name, issues)| {
                name == "Session"
                    && issues
                        .iter()
                        .any(|s| s.contains("song start") && s.contains("48 kHz"))
            }));
            assert!(
                made.missing.iter().any(|(name, issues)| name == "Keys"
                    && issues.iter().any(|s| s.contains("tempo map")))
            );
        }
        let doc = Document::decode(&fs::read(made.finish().unwrap()).unwrap()).unwrap();
        assert!(doc.midi_playlists.is_empty() && doc.midi_clips.is_empty());
    }
    // A tempo map we cannot write would put the notes in the wrong place.
    now.sample_rate = 44_100;
    now.tracks[1].clips.clear();
    let target = dir.path().join("Unsupported");
    let made = export(&now, (&project, &MediaPool::default()), &target).unwrap();
    assert!(
        made.missing
            .iter()
            .any(|(track, msg)| track == "Keys" && msg.iter().any(|m| m.contains("tempo map")))
    );
    let doc = Document::decode(&fs::read(made.finish().unwrap()).unwrap()).unwrap();
    assert!(doc.midi_playlists.is_empty() && doc.midi_clips.is_empty());
}
