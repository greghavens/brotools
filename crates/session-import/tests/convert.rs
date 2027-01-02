use brotools_engine::{Result, Session};
use brotools_session_import::convert;
use std::fs;

const TEXT: &str = "SESSION NAME:\tSynthetic\nSAMPLE RATE:\t48000.000000\n# OF AUDIO TRACKS:\t2\n\nC L I P  L I S T I N G\nCLIP NAME\tFILE NAME\nPrint\tAudio.wav\n\nT R A C K  L I S T I N G\nTRACK NAME:\tDialog\nCHANNEL\tEVENT\tCLIP NAME\tSTART TIME\tEND TIME\tDURATION\tSTATE\n1\t1\tPrint\t3\t5\t2\tUnmuted\n\nTRACK NAME:\tAlt\nSTATE:\tMuted\nCHANNEL\tEVENT\tCLIP NAME\tSTART TIME\tEND TIME\tDURATION\n1\t1\tPrint\t0\t2\t2\n";

fn fixture() -> Result<tempfile::TempDir> {
    fixture_frames(2)
}

fn fixture_frames(frames: usize) -> Result<tempfile::TempDir> {
    let dir = tempfile::tempdir()?;
    let wav = dir.path().join("Audio.wav");
    let mut w = hound::WavWriter::create(
        wav,
        hound::WavSpec {
            channels: 1,
            sample_rate: 48000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )?;
    w.write_sample(8192i16)?;
    for _ in 1..frames {
        w.write_sample(-8192i16)?;
    }
    w.finalize()?;
    Ok(dir)
}
#[test]
fn repeated_listed_offsets_are_absolute_and_diagnostics_name_the_event() -> Result<()> {
    let dir = fixture_frames(5)?;
    let info = dir.path().join("events.txt");
    let edl = concat!(
        "SAMPLE RATE:\t48000\n",
        "CLIP NAME\tFILE NAME\tSOURCE OFFSET (SAMPLES)\n",
        "Phrase\tAudio.wav\t2\n",
        "TRACK NAME:\tRepeated\n",
        "CLIP NAME\tSTART TIME\tDURATION\n",
        "Phrase\t0\t3\n",
        "Phrase\t6\t2\n",
        "CLIP NAME\tSTART TIME\tDURATION\tSOURCE OFFSET (SAMPLES)\n",
        "Phrase\t10\t1\t2\n"
    );
    fs::write(&info, edl)?;
    let target = dir.path().join("Session");
    let project = convert(&info, dir.path(), &target)?;
    let doc = Session::load(&project)?;
    let events = doc.tracks[0]
        .clips
        .iter()
        .map(|c| (c.start, c.offset, c.frames))
        .collect::<Vec<_>>();
    assert_eq!(events, [(0, 2, 3), (6, 2, 2), (10, 2, 1)]);
    // These are literal clip names in a full event row. A header-like
    // title cannot terminate the playlist or change its column mapping.
    for (index, title) in [
        "Track Name",
        "Clip Name",
        "Region Name",
        "Sample Rate",
        "# Of Audio Tracks",
        "State",
    ]
    .iter()
    .enumerate()
    {
        // The same title can identify a recording in the source list,
        // where the timeline has to resolve its trim by name.
        let listing = format!(
            "SAMPLE RATE:\t48000\nCLIP NAME\tSOURCE FILE\tSOURCE OFFSET (SAMPLES)\n\
             {title}\tAudio.wav\t2\nTRACK NAME:\tOriginal\t\n\
             CLIP NAME\tSTART TIME\tDURATION\n{title}\t0\t2\n{title}\t2\t1\n"
        );
        fs::write(&info, &listing)?;
        let target = dir.path().join(format!("Sources-{index}"));
        let path = convert(&info, dir.path(), &target)?;
        let doc = Session::load(&path)?;
        assert_eq!(doc.tracks.len(), 1, "{title}");
        assert_eq!(doc.tracks[0].name, "Original");
        assert_eq!(doc.tracks[0].clips.len(), 2);
        for clip in &doc.tracks[0].clips {
            assert_eq!(clip.props.name.as_deref(), Some(*title));
            assert_eq!(clip.offset, 2);
        }
        let text = format!(
            "SAMPLE RATE:\t48000\nTRACK NAME:\tOriginal\n\
             CLIP NAME\tSOURCE FILE\tSTART TIME\tDURATION\tSOURCE OFFSET (SAMPLES)\n\
             First\tAudio.wav\t0\t1\t0\n{title}\tAudio.wav\t1\t1\t2\n\
             Last\tAudio.wav\t2\t1\t3\n"
        );
        fs::write(&info, &text)?;
        let target = dir.path().join(format!("Names-{index}"));
        let path = convert(&info, dir.path(), &target)?;
        let doc = Session::load(&path)?;
        assert_eq!(doc.tracks.len(), 1, "{title}");
        assert_eq!(doc.tracks[0].name, "Original");
        let clips = doc.tracks[0]
            .clips
            .iter()
            .map(|c| (c.props.name.as_deref(), c.start, c.offset))
            .collect::<Vec<_>>();
        assert_eq!(
            clips,
            [
                (Some("First"), 0, 0),
                (Some(*title), 1, 2),
                (Some("Last"), 2, 3)
            ]
        );
        let mut sound = [[0.; 2]; 3];
        let mut player = doc.prepare(&path)?;
        player.play();
        player.render(&mut sound);
        assert_eq!(sound, [[0.25; 2], [-0.25; 2], [-0.25; 2]]);
        assert_eq!(fs::read_to_string(target.join("Source.txt"))?, text);
    }
    let transitions = concat!(
        "SAMPLE RATE:\t48000\nTRACK NAME:\tFirst\n",
        "CLIP NAME\tSTART TIME\tDURATION\tSOURCE FILE\tCOMMENTS\n",
        "Track Name\t0\t5\tAudio.wav\tFirst event\n",
        "TRACK NAME:\tClip Name\t\t\t\n",
        "EVENT\tREGION NAME\tSTART TIME\tDURATION\tFILE NAME\tCOMMENTS\n",
        "1\tClip Name\t5\t5\tAudio.wav\tStart Time\n",
        "2\tRegion Name\t10\t5\tAudio.wav\tSource File\n"
    );
    let repeated = format!("# OF AUDIO TRACKS:\t2\n# of audio tracks:\t2\n{transitions}");
    fs::write(&info, repeated)?;
    let target = dir.path().join("Transitions");
    let doc = Session::load(&convert(&info, dir.path(), &target)?)?;
    assert_eq!(doc.tracks.len(), 2);
    assert_eq!(doc.tracks[0].clips.len(), 1);
    assert_eq!(doc.tracks[1].name, "Clip Name");
    assert_eq!(doc.tracks[1].clips.len(), 2);
    assert_eq!(doc.tracks[1].clips[1].start, 10);
    for (invalid, why) in [
        (
            format!("# OF AUDIO TRACKS:\t7\n# of audio tracks:\t2\n{transitions}"),
            "line 2: conflicting audio track count",
        ),
        (
            transitions.replace(
                "Track Name\t0\t5\tAudio.wav\tFirst event",
                "Clip Name\t-1\t+5\tAudio.wav\tStart Time",
            ),
            "line 4: use integer samples",
        ),
        (
            transitions.replace(
                "Track Name\t0\t5\tAudio.wav\tFirst event",
                "Region Name\t +3 \t -2\tAudio.wav\tStart Time",
            ),
            "line 4: use integer samples",
        ),
        (
            transitions.replace("Track Name\t0\t5", "Track Name\t0\t"),
            "line 4: missing or inconsistent event boundaries",
        ),
        (
            transitions.replace("Clip Name\t5\t5", "Clip Name\tbad\t5"),
            "line 7: START TIME",
        ),
        (
            edl.replace("Phrase\t10\t1\t2", "Phrase\t10\t1\t3"),
            "line 9: conflicting source offsets for Phrase",
        ),
        (
            edl.replace("Phrase\t6\t2", "Phrase\t6\t4"),
            "line 7: source trim exceeds the recording for Phrase",
        ),
        (
            edl.replace("Audio.wav\t2", "Audio.wav\t18446744073709551615")
                .replace("Phrase\t10\t1\t2", "Phrase\t10\t1\t18446744073709551615"),
            "line 6: source trim exceeds the recording for Phrase",
        ),
    ] {
        fs::write(&info, invalid)?;
        let destination = dir.path().join("Refused");
        let error = convert(&info, dir.path(), &destination)
            .unwrap_err()
            .to_string();
        assert!(error.contains(why), "{error}");
        assert!(!destination.exists());
    }
    Ok(())
}
#[test]
fn portable_project_keeps_the_export_and_track_order() -> Result<()> {
    let input = fixture()?;
    let output = tempfile::tempdir()?;
    let info = input.path().join("edit.txt");
    let folder = output.path().join("new");
    for extension in ["OMF", "omfi"] {
        let unsupported = info.with_extension(extension);
        fs::write(&unsupported, TEXT)?;
        let error = convert(&unsupported, input.path(), &folder).unwrap_err();
        assert!(error.to_string().contains("OMF import"), "{error}");
        assert!(!folder.exists());
        let opened = brotools_session_import::open(&unsupported, &Default::default());
        assert!(matches!(opened, Err(e) if e.to_string().contains("OMF import")));
        assert!(!input.path().join("edit - Bro Tools").exists());
        assert_eq!(fs::read_to_string(unsupported)?, TEXT);
    }
    fs::write(&info, TEXT)?;
    let path = convert(&info, input.path(), &folder)?;
    assert!(convert(&info, input.path(), &folder).is_err());
    let accented = TEXT.replace("Dialog", "Entrée 🎤");
    for (i, (encoding, ending)) in [("UTF-16LE", "\r\n"), ("UTF-16BE", "\r"), ("UTF-8", "\n")]
        .into_iter()
        .enumerate()
    {
        let text = format!("\u{feff}{}", accented.replace('\n', ending));
        let bytes = match encoding {
            "UTF-16LE" => text
                .encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect::<Vec<_>>(),
            "UTF-16BE" => text.encode_utf16().flat_map(u16::to_be_bytes).collect(),
            _ => text.into_bytes(),
        };
        fs::write(&info, &bytes)?;
        let destination = output.path().join(format!("encoded-{i}"));
        let project = convert(&info, input.path(), &destination)?;
        let doc = Session::load(&project)?;
        assert_eq!(doc.tracks[0].name, "Entrée 🎤");
        assert_eq!(doc.tracks[0].clips[0].start, 3);
        assert_eq!(fs::read(destination.join("Source.txt"))?, bytes);
        let report: serde_json::Value =
            serde_json::from_slice(&fs::read(destination.join("Import.json"))?)?;
        assert_eq!(report["encoding"], encoding);
        assert_eq!(report["tracks"][0]["events"][0]["line"], 12);
    }
    drop(input);
    assert_eq!(fs::read_to_string(folder.join("Source.txt"))?, TEXT);
    assert_eq!(fs::read_dir(folder.join("Audio"))?.count(), 1);
    let doc = Session::load(&path)?;
    assert_eq!(doc.tracks[0].name, "Dialog");
    assert!(doc.tracks[1].mute);
    let mut player = doc.prepare(&path)?;
    player.play();
    let mut frames = [[0.; 2]; 5];
    player.render(&mut frames);
    assert_eq!(frames, [[0.; 2], [0.; 2], [0.; 2], [0.25; 2], [-0.25; 2]]);
    Ok(())
}
#[test]
fn rejects_ambiguous_or_incomplete_conversions() -> Result<()> {
    let dir = fixture()?;
    let info = dir.path().join("edit.txt");
    let dest = dir.path().join("new");
    let encoded = format!("\u{feff}{TEXT}")
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect::<Vec<_>>();
    for invalid in [
        [&encoded[..], &[0x00]].concat(),
        [&encoded[..], &[0x00, 0xd8]].concat(),
        encoded[2..].to_vec(),
        TEXT.replace("Dialog", "Vocal\0").into_bytes(),
        [TEXT.as_bytes(), &[0xff]].concat(),
        [0xff, 0xfe, 0, 0].to_vec(),
    ] {
        fs::write(&info, invalid)?;
        assert!(convert(&info, dir.path(), &dest).is_err());
        assert!(!dest.exists());
    }
    for text in [
        TEXT.replace("Audio.wav", "Lost.wav"),
        TEXT.replace("3\t5\t2", "3\t4\t1"),
        TEXT.replace("3\t5\t2", "3\t8\t2"),
        TEXT.replace("Unmuted", "Unknown"),
        TEXT.replace("3\t5", "00:01:01:00\t5"),
        TEXT.replace("48000", "44100"),
    ] {
        fs::write(&info, text)?;
        assert!(convert(&info, dir.path(), &dest).is_err());
        assert!(!dest.exists());
    }
    Ok(())
}

#[test]
fn marker_table_imports_sample_locations_and_reports_invalid_rows() -> Result<()> {
    let dir = fixture()?;
    let info = dir.path().join("edit.txt");
    let heading =
        "M A R K E R S  L I S T I N G\n#\tLOCATION\tTIME REFERENCE\tUNITS\tNAME\tCOMMENTS\n";
    let table = format!(
        "{heading}9\t3\t1|2\tTicks\tEntrée\tstart dialog\n10\t00:00:01:00\t2|1\tTicks\tTimecode\t\n9\t4\t2|2\tTicks\tDuplicate\t\n"
    );
    for (i, text) in [format!("{table}{TEXT}"), format!("{TEXT}{table}")]
        .into_iter()
        .enumerate()
    {
        fs::write(&info, &text)?;
        let dest = dir.path().join(format!("new{i}"));
        let path = convert(&info, dir.path(), &dest)?;
        let doc = Session::load(&path)?;
        assert_eq!(doc.locations.len(), 1);
        let loc = &doc.locations[0];
        assert_eq!((loc.start, loc.number), (3, 9));
        assert_eq!(loc.name, "Entrée");
        assert_eq!(loc.comments, "start dialog");
        let report = fs::read_to_string(dest.join("Import.json"))?;
        assert_eq!(report.matches("marker retained in source only").count(), 2);
        assert_eq!(fs::read_to_string(dest.join("Source.txt"))?, text);
    }
    // The same printed values must describe every EDL row and its markers.
    let dir = fixture_frames(8008)?;
    let info = dir.path().join("printing.txt");
    let listing = |header: &str, start: &str, end: &str, duration: &str, offset: &str| {
        format!(
            "SAMPLE RATE:\t48000\n{header}TRACK NAME:\tPiano\nCLIP NAME\tSTART TIME\tEND TIME\tDURATION{offset}\nAudio\t{start}\t{end}\t{duration}{}\n{heading}1\t{start}\t1|1\tTicks\tCue\t\n",
            if offset.is_empty() { "" } else { "\t32" }
        )
    };
    let trim = "\tSOURCE OFFSET (SAMPLES)";
    let elapsed = listing(
        "TIME FORMAT:\tMin:Secs\n",
        "1:00.125",
        "1:00.130",
        "0:00.005",
        trim,
    );
    let clock = listing(
        "TIMECODE FORMAT:\t24 Frame\nSESSION START TIMECODE:\t01:00:00:00\n",
        "01:00:01:00.50",
        "01:00:01:01.75",
        "00:00:00:01.25",
        trim,
    );
    let drop = listing(
        "TIME FORMAT:\tTimecode\nTIMECODE FORMAT:\t29.97 Drop Frame\nSESSION START TIMECODE:\t00:00:00;00\n",
        "00:01:00;02",
        "00:01:00;07",
        "00:00:00;05",
        "",
    );
    for (i, (edl, at, frames, offset, clock, kind)) in [
        (&elapsed, 2_886_000, 240, 32, "00:00:00:00", "Minutes"),
        (
            &listing("", "0:00:00.010", "0:00:00.015", "0:00:00.005", trim),
            480,
            240,
            32,
            "00:00:00:00",
            "Minutes",
        ),
        (&clock, 49_000, 2500, 32, "01:00:00:00", "Timecode"),
        (&drop, 2_882_880, 8008, 0, "00:00:00;00", "Timecode"),
    ]
    .into_iter()
    .enumerate()
    {
        fs::write(&info, edl)?;
        let dest = dir.path().join(format!("timed{i}"));
        let path = convert(&info, dir.path(), &dest)?;
        let doc = Session::load(&path)?;
        let clip = &doc.tracks[0].clips[0];
        assert_eq!((clip.start, clip.frames, clip.offset), (at, frames, offset));
        assert_eq!(doc.locations[0].start, at);
        assert_eq!(doc.timecode.show(0, doc.sample_rate), clock);
        let report: serde_json::Value =
            serde_json::from_slice(&fs::read(dest.join("Import.json"))?)?;
        assert_eq!(report["time_base"]["format"], kind);
        assert_eq!(report["marker_warnings"], serde_json::json!([]));
    }
    let dest = dir.path().join("bad");
    for invalid in [
        elapsed.replace("1:00.125", "1:60.125"),
        elapsed.replace("1:00.125", "1:00.12501"),
        elapsed.replace("0:00.005", "240"),
        elapsed.replace("Min:Secs", "Samples"),
        elapsed.replace("Min:Secs", "Bars:Beats"),
        elapsed.replace("SOURCE OFFSET (SAMPLES)", "SOURCE OFFSET"),
        elapsed.replace("END TIME", "END TIME\tEND TIME"),
        elapsed.replace("1:00.125", "18446744073709551615:00.125"),
        clock.replace("TIMECODE FORMAT:\t24 Frame\n", ""),
        clock.replace("SESSION START TIMECODE:\t01:00:00:00\n", ""),
        clock.replace(
            "SESSION START TIMECODE:\t01:00:00:00",
            "SESSION START TIMECODE:\t01:00:01:01",
        ),
        clock.replace("24 Frame", "24 Frame\nTIMECODE FORMAT:\t25 Frame"),
        clock.replace("01:00:01:00.50", "01:00:01:00.500"),
        clock.replace("01:00:01:01.75", "01:00:01:01.76"),
        drop.replace("00:01:00;02", "00:01:00;01"),
        drop.replace("00:01:00;07", "00:01:00;06"),
        drop.replace("29.97 Drop Frame", "29.97 Frame"),
    ] {
        fs::write(&info, &invalid)?;
        assert!(convert(&info, dir.path(), &dest).is_err(), "{invalid}");
        assert!(!dest.exists());
    }
    Ok(())
}

#[test]
fn distinct_edl_origins_cannot_silently_resolve_to_one_file() -> Result<()> {
    let dir = fixture()?;
    let info = dir.path().join("edit.txt");
    let listed = TEXT.replace("Print\tAudio.wav", "Print\tA/Audio.wav\nOther\tB/Audio.wav");
    let inline = concat!(
        "SAMPLE RATE:\t48000\nTRACK NAME:\tEdit\n",
        "CLIP NAME\tSOURCE FILE\tSTART TIME\tDURATION\n",
        "First\tA/Audio.wav\t0\t2\nSecond\tB\\AUDIO.WAV\t2\t2\n"
    );
    let dest = dir.path().join("new");
    for edl in [
        listed.replace("Print\t0\t2", "Other\t0\t2"),
        inline.to_owned(),
        listed,
    ] {
        fs::write(&info, &edl)?;
        let err = convert(&info, dir.path(), &dest).unwrap_err().to_string();
        assert!(err.contains("conflicting original WAV references"), "{err}");
        assert!(!dest.exists());
    }
    fs::copy(dir.path().join("Audio.wav"), dir.path().join("Other.wav"))?;
    fs::write(
        &info,
        TEXT.replace(
            "Print\tAudio.wav",
            "Print\tAudio.wav\nTake1\tA/Other.wav\nTake2\tB/Other.wav",
        ),
    )?;
    let session = Session::load(&convert(&info, dir.path(), &dest)?)?;
    assert_eq!(session.tracks.len(), 2);
    assert_eq!(fs::read_dir(dest.join("Audio"))?.count(), 1);
    Ok(())
}

#[test]
fn trimmed_muted_events_and_static_gain_survive_restore() -> Result<()> {
    let dir = fixture()?;
    let info = dir.path().join("session.txt");
    let text = "SAMPLE RATE:\t48000\nTRACK NAME:\tPickup\nCLIP NAME\tSTART TIME\tEND TIME\tDURATION\tSOURCE OFFSET (SAMPLES)\tSTATE\tCLIP GAIN\nAudio\t0\t1\t1\t0\tMuted\t-6.0 dB\nAudio\t1\t2\t1\t1\tUnmuted\t+6 dB\n";
    fs::write(&info, text)?;
    let dest = dir.path().join("converted");
    let path = convert(&info, dir.path(), &dest)?;
    let mut doc = Session::load(&path)?;
    let mut out = [[0.; 2]; 2];
    let mut player = doc.prepare(&path)?;
    player.play();
    player.render(&mut out);
    assert_eq!(out[0], [0.; 2]);
    assert!((out[1][0] + 0.49881557).abs() < 1e-6);
    let (first, second) = (&doc.tracks[0].clips[0], &doc.tracks[0].clips[1]);
    assert_eq!(first.media, second.media);
    assert_eq!(first.sha256, second.sha256);
    assert!(first.muted);
    assert_eq!(second.offset, 1);
    assert_eq!(fs::read_dir(dest.join("Audio"))?.count(), 1);
    doc.tracks[0].clips[0].muted = false;
    let mut player = doc.prepare(&path)?;
    player.play();
    player.render(&mut out);
    assert!((out[0][1] - 0.1252968).abs() < 1e-6);
    for (i, invalid) in [
        text.replace("-6.0 dB", "NaN dB"),
        text.replace("-6.0 dB", "-6.0"),
        text.replace("SOURCE OFFSET (SAMPLES)", "SOURCE OFFSET\tSOURCE OFFSET"),
        text.replace("\t1\tUnmuted", "\t2\tUnmuted"),
        text.replace("\t1\tUnmuted", "\t18446744073709551615\tUnmuted"),
        text.replace("STATE\tCLIP GAIN", "STATE\tCLIP STATE"),
    ]
    .into_iter()
    .enumerate()
    {
        fs::write(&info, invalid)?;
        let bad = dir.path().join(format!("bad{i}"));
        assert!(convert(&info, dir.path(), &bad).is_err());
        assert!(!bad.exists());
    }

    let mut wav = hound::WavWriter::create(
        dir.path().join("Pair.wav"),
        hound::WavSpec {
            channels: 2,
            sample_rate: 48000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )?;
    for sample in [8192i16, -8192, 4096, -16384, 2048, -4096, 1024, -2048] {
        wav.write_sample(sample)?;
    }
    wav.finalize()?;
    let edl = concat!(
        "SAMPLE RATE:\t48000\nCLIP NAME\tFILE NAME\tSOURCE OFFSET (SAMPLES)\tSOURCE CHANNEL\n",
        "Spot\tPair.wav\t0\t1\nPickup\tPair.wav\t1\tRight\nTRACK NAME:\tSides\n",
        "CLIP NAME\tSTART TIME\tEND TIME\nPickup\t0\t2\n",
        "CLIP NAME\tSOURCE FILE\tSTART TIME\tDURATION\tSOURCE OFFSET (SAMPLES)\tFILE CHANNEL\n",
        "Spot\tPair.wav\t2\t1\t0\tLeft\nMix\tPair.wav\t3\t1\t2\tStereo\n"
    );
    fs::write(&info, edl)?;
    let dest = dir.path().join("sides");
    let path = convert(&info, dir.path(), &dest)?;
    let doc = Session::load(&path)?;
    let clip = &doc.tracks[0].clips[0];
    assert_eq!(
        (
            clip.offset,
            clip.frames,
            clip.props.name.as_deref(),
            clip.props.channel
        ),
        (1, 2, Some("Pickup"), Some(1))
    );
    let mut out = [[0.; 2]; 4];
    let mut player = doc.prepare(&path)?;
    player.play();
    player.render(&mut out);
    assert_eq!(out, [[-0.5; 2], [-0.125; 2], [0.25; 2], [0.0625, -0.125]]);
    assert_eq!(fs::read_dir(dest.join("Audio"))?.count(), 1);
    let report: serde_json::Value = serde_json::from_slice(&fs::read(dest.join("Import.json"))?)?;
    let event = &report["tracks"][0]["events"][0];
    assert_eq!(event["source"], "Pair.wav");
    assert_eq!(event["offset"], 1);
    assert_eq!(event["source_channel"], "Right");

    let pickup = |column: &str, value: &str| {
        edl.replace(
            "END TIME\nPickup\t0\t2",
            &format!("END TIME\t{column}\nPickup\t0\t2\t{value}"),
        )
    };
    let bad = dir.path().join("rejected");
    for (columns, values, field) in [
        ("FILE NAME\tSOURCE FILE", "Pair.wav\tAudio.wav", "FILE NAME"),
        (
            "SOURCE OFFSET\tSOURCE OFFSET (SAMPLES)",
            "1\t0",
            "SOURCE OFFSET",
        ),
        (
            "SOURCE CHANNEL\tFILE CHANNEL",
            "Right\tLeft",
            "SOURCE CHANNEL",
        ),
        ("STATE\tCLIP STATE", "Muted\tActive", "STATE"),
        ("CLIP GAIN\tCLIP GAIN (DB)", "0 dB\t6", "CLIP GAIN"),
        ("REGION NAME", "Spot", "CLIP NAME"),
    ] {
        fs::write(&info, pickup(columns, values))?;
        let err = convert(&info, dir.path(), &bad).unwrap_err().to_string();
        assert!(err.contains(&format!("ambiguous {field}")), "{err}");
        assert!(!bad.exists());
    }
    for invalid in [
        pickup("SOURCE OFFSET", "0"),
        pickup("FILE CHANNEL", "Left"),
        pickup("SOURCE FILE", "Audio.wav"),
        pickup("CHANNEL", "2"),
        pickup("SOURCE CHANNEL\tFILE CHANNEL", "Right\tRight"),
        pickup("REGION NAME", "Pickup"),
        edl.replace("SOURCE CHANNEL", "CHANNEL")
            .replace("Right", "1"),
        edl.replace(
            "SOURCE OFFSET (SAMPLES)\tSOURCE CHANNEL",
            "ORIGINAL TIME STAMP\tSOURCE CHANNEL",
        ),
        edl.replace("Pickup\tPair.wav\t1", "Pickup\tAudio.wav\t0"),
        edl.replace("Right", "0"),
        edl.replace("Pickup\t0\t2", "Pickup\t0\t"),
        edl.replace("Pickup\t0\t2", "Pickup\t3\t2"),
        edl.replace("Spot\tPair.wav\t2", "Spot\tPair.wav\t18446744073709551615"),
    ] {
        fs::write(&info, &invalid)?;
        assert!(convert(&info, dir.path(), &bad).is_err(), "{invalid}");
        assert!(!bad.exists());
    }
    Ok(())
}
