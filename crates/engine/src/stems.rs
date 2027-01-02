//! Consolidate the inputs of the stereo master without printing feeds twice.
use super::*;
use std::{fs, ops::Range};

impl Session {
    /// Whether what this track plays into a path is a stem of that. A Master Fader plays
    /// into none, as it is a part of its path.
    pub(super) fn gives_stem(&self, i: usize) -> bool {
        let track = &self.tracks[i];
        self.is_active(i) && !track.is_control() && !track.is_master()
    }
    /// Print a separate session for a single mix path. The master keeps its
    /// existing direct-strip renderer and manifest.
    pub fn print_path_stems(
        &self,
        project: &Path,
        destination: &Path,
        source: MixSource,
        range: Option<Range<u64>>,
        pool: &mut MediaPool,
    ) -> Result<PathBuf> {
        if source == MixSource::Master {
            return self.print_stems(project, destination, range, pool);
        }
        if destination.try_exists()? {
            return Err("choose a new stem directory".into());
        }
        let (_, title) = self
            .mix_sources()
            .into_iter()
            .find(|(s, _)| *s == source)
            .ok_or("choose an active output or bus")?;
        let (kind, wide) = match source {
            MixSource::Output(i) => ("output", self.outputs[i].wide),
            MixSource::Bus(i) => ("bus", self.tracks[i].routing.wide),
            MixSource::OutputSpeaker(..) | MixSource::BusSpeaker(..) => {
                return Err("select the complete bus or output for a stem session".into());
            }
            MixSource::Master => unreachable!(),
        };
        let mut indices = Vec::new();
        let mut names = Vec::new();
        for (i, t) in self
            .tracks
            .iter()
            .enumerate()
            .filter(|(i, _)| self.gives_stem(*i))
        {
            if t.routing.output.as_ref() != Some(&title)
                && !t.routing.sends.iter().any(|s| s.bus == title)
            {
                continue;
            }
            if let Some(layout) = wide {
                for speaker in layout.speakers() {
                    indices.push(i);
                    names.push(format!("{} · {}", t.name, speaker.name));
                }
            } else {
                indices.push(i);
                names.push(t.name.clone());
            }
        }
        if indices.is_empty() {
            return Err("nothing feeds this path".into());
        }
        let stage = tempfile::tempdir_in(parent(destination))?;
        let root = stage.path();
        let options = Mixdown {
            sources: vec![source],
            range: range.clone(),
            name: "Stem".into(),
            folder: root.join("Audio"),
            format: if wide.is_some() {
                Format::MultipleMono
            } else {
                Format::Interleaved
            },
            depth: Depth::Float,
            flac: false,
            stems: true,
            rate: None,
        };
        let watch = pool.watch.clone().unwrap_or_default();
        let printed = self.bounce_mix(project, pool, &options, &Reserved::default(), &watch)?;
        if printed.len() != indices.len() {
            return Err("unexpected stem count".into());
        }
        let files = printed
            .iter()
            .map(|p| p.as_ref().to_path_buf())
            .collect::<Vec<_>>();
        drop(printed);
        let path = root.join("Stems.brotools");
        let mut result = Session::stems(&path, &files)?;
        let frames = result.tracks[0].clips[0].frames;
        let bounds = range.unwrap_or(0..frames);
        let mut taken = std::collections::BTreeSet::new();
        let mut rows = Vec::new();
        for ((t, name), &index) in result.tracks.iter_mut().zip(names).zip(&indices) {
            t.name = name.clone();
            let mut number = 2;
            while !taken.insert(t.name.to_lowercase()) {
                t.name = format!("{name} ({number})");
                number += 1;
            }
            rows.push(serde_json::json!({"source_track_index":index,"source_name":self.tracks[index].name,"label":t.name,"file":t.clips[0].media}));
            if t.clips[0].frames != bounds.end - bounds.start {
                return Err("short stem render".into());
            }
        }
        result.bind_media(&path)?;
        result.save_new(&path)?;
        let mapping = serde_json::json!({
            "schema":"brotools.stems/1","start_frame":bounds.start,"end_exclusive":bounds.end,
            "source_track_indices":indices,"stems":rows,"sample_rate":self.sample_rate,"path":title,"kind":kind,
            "scope":"Contributors to the selected path, in track order. Wide paths split each track into speaker channels."
        });
        publish(&root.join("Stems.json"), |f| {
            serde_json::to_writer_pretty(f, &mapping)?;
            Ok(())
        })?;
        fs::create_dir(destination)?;
        for name in ["Audio", "Stems.json", "Stems.brotools"] {
            fs::rename(root.join(name), destination.join(name))?;
        }
        Ok(destination.join("Stems.brotools"))
    }
    /// Offline only. Every WAV has a common origin and length. The caller
    /// chooses a new destination so failed renders cannot replace user media.
    pub fn print_stems(
        &self,
        project: &Path,
        destination: &Path,
        range: Option<Range<u64>>,
        pool: &mut MediaPool,
    ) -> Result<PathBuf> {
        if destination.try_exists()? {
            return Err("choose a new stem directory".into());
        }
        let own = self.hosted(pool, plugins::Use::Print);
        let watch = pool.watch.clone();
        render::whole(watch.as_deref(), || {
            own.stems_once(project, destination, range.clone(), pool)
        })
    }
    fn stems_once(
        &self,
        project: &Path,
        destination: &Path,
        range: Option<Range<u64>>,
        pool: &mut MediaPool,
    ) -> Result<PathBuf> {
        // They are what the Master Fader of the stereo master gets.
        if let Some(own) = self.master_of(&MasterPath::Main) {
            let mut bare = self.clone();
            if let Some(master) = &mut bare.tracks[own].routing.master {
                master.path = MasterPath::Nothing;
            }
            return bare.stems_once(project, destination, range, pool);
        }
        let mut player = self.compile(project, pool)?;
        player.whole = range.is_none();
        // What plays, not what the document says.
        let heard = self.heard()?;
        let doc = heard.played()?;
        // Whole sessions include plug-in tails. A chosen range stays exact.
        let limit = player.end()
            + if range.is_none() {
                player.master_tail()
            } else {
                0
            };
        let range = range.unwrap_or(0..limit);
        if range.is_empty()
            || range.end > limit
            || range.end - range.start > (u32::MAX as u64 - 128) / 8
        {
            return Err("invalid stem range or exceeds RIFF capacity".into());
        }
        let direct = player.graph.is_none();
        if direct {
            (player.graph, _) = routing::Graph::compile(
                &doc.tracks,
                true,
                self.sample_rate,
                self.grouping.uncompensated,
            )?;
        }
        let inputs = player
            .graph
            .as_ref()
            .ok_or("missing routing graph")?
            .master_inputs()
            .filter(|&i| {
                let track = doc.tracks[i].routing.folds.unwrap_or(i);
                self.gives_stem(track)
            })
            .collect::<Vec<_>>();
        // A surround bus plays into the master by a strip that folds it down.
        let tracks = inputs.iter();
        let tracks = tracks.map(|&i| doc.tracks[i].routing.folds.unwrap_or(i));
        let tracks = tracks.collect::<Vec<_>>();
        if inputs.is_empty() {
            return Err("no master inputs".into());
        }
        let stage = tempfile::tempdir_in(parent(destination))?;
        let root = stage.path();
        let audio = root.join("Audio");
        fs::create_dir(&audio)?;
        let spec = hound::WavSpec {
            channels: 2,
            sample_rate: self.sample_rate,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        };
        let mut files = Vec::new();
        let mut writers = Vec::new();
        for i in 1..=inputs.len() {
            let path = audio.join(format!("{i:06}.wav"));
            writers.push(hound::WavWriter::new(
                BufWriter::new(File::create_new(&path)?),
                spec,
            )?);
            files.push(path);
        }
        let mut scratch = [[0.; 2]; routing::TILE];
        let mut made = automation::Lanes::default();
        let lanes = inputs.iter().map(|&i| {
            let t = &doc.tracks[i];
            made.pan(&t.pan_points, t.pan.map_or(0., |p| p.center))
        });
        let mut paths = lanes.collect::<Result<Vec<_>>>()?;
        // Plug-in tails depend on earlier audio, so start from the beginning.
        // Each stem then drops its own latency to stay on the common origin.
        let processed = player.processed();
        let late = {
            let graph = player.graph.as_ref().ok_or("missing stem graph")?;
            inputs
                .iter()
                .map(|&i| (graph.late[i] as u64, graph.offsets[i]))
                .collect::<Vec<_>>()
        };
        // One that is put earlier or later leaves that much sooner or later. What is
        // ahead of the first frame is silent.
        let leaves = |at: u64, (late, offset): (u64, i64)| (at + late) as i64 - offset;
        let ends = late.iter().map(|&l| leaves(range.end, l)).max();
        let last = u64::try_from(ends.unwrap_or(0)).unwrap_or(0);
        for (writer, &late) in writers.iter_mut().zip(&late) {
            let still = u64::try_from(-leaves(range.start, late)).unwrap_or(0);
            for _ in 0..2 * still.min(range.end - range.start) {
                writer.write_sample(0f32)?;
            }
        }
        let mut first = if processed { 0 } else { range.start };
        player.seek(first);
        player.play();
        while first < last {
            let count = (last - first).min(routing::TILE as u64) as usize;
            // Exactly one tile per call. The graph retains each strip's input
            // sum until the next call. Deliberately ignore live monitor solo.
            if processed {
                player.step(&mut scratch[..count]);
            } else {
                player.render(&mut scratch[..count]);
            }
            player.sound()?;
            let graph = player.graph.as_ref().ok_or("missing stem graph")?;
            let feeds = writers.iter_mut().zip(&inputs).zip(&late);
            for (slot, ((writer, &index), &late)) in feeds.enumerate() {
                let from = leaves(range.start, late).max(first as i64) as u64;
                let to = leaves(range.end, late).clamp(0, (first + count as u64) as i64) as u64;
                let late = late.0;
                if from >= to {
                    continue;
                }
                let [gain, _, left, right, ..] = player.mixer.read(index);
                let placed = doc.tracks[index].pan.is_some();
                let mut curve =
                    automation::Curve::new(&player.curves[index], from.saturating_sub(late));
                let path = &mut paths[slot];
                path.seek(from.saturating_sub(late));
                let span = (from - first) as usize..(to - first) as usize;
                for (at, frame) in (from..).zip(&graph.buffers[index][span]) {
                    // The first value also holds for what an advance brought ahead.
                    if at <= late {
                        curve = automation::Curve::new(&player.curves[index], 0);
                        path.seek(0);
                    }
                    let scale = curve.sample();
                    let spot = match path.sample() {
                        Some(spot) => pan::place(*frame, spot),
                        None if placed => pan::place(*frame, [left, right]),
                        None => *frame,
                    };
                    for ch in 0..2 {
                        let x = if direct && !processed {
                            frame[ch]
                        } else {
                            spot[ch] * gain[ch] * scale
                        };
                        if !x.is_finite() {
                            return Err(format!("stem overflow on track {}", index + 1).into());
                        }
                        writer.write_sample(x)?;
                    }
                }
            }
            first += count as u64;
        }
        player.rung_out()?;
        for writer in writers {
            writer.finalize()?;
        }
        drop(player);
        for file in &files {
            File::options().write(true).open(file)?.sync_all()?;
        }
        let path = root.join("Stems.brotools");
        let mut result = Session::stems(&path, &files)?;
        for (t, &index) in result.tracks.iter_mut().zip(&tracks) {
            t.name.clone_from(&self.tracks[index].name);
            if t.clips[0].frames != range.end - range.start {
                return Err("short stem render".into());
            }
        }
        result.bind_media(&path)?;
        let mapping = serde_json::json!({
            "schema":"brotools.stems/1","start_frame":range.start,"end_exclusive":range.end,
            "source_track_indices":tracks,"sample_rate":self.sample_rate,
            "scope":"Stereo master inputs, zero based indices in mix order. Faders, mute, sends and automation printed. Upstream feeds included in their returns."
        });
        publish(&root.join("Stems.json"), |f| {
            serde_json::to_writer_pretty(f, &mapping)?;
            Ok(())
        })?;
        // All sources above are freshly finalized stereo float files, with
        // checked lengths and finite samples. Avoid decoding a second session.
        publish(&path, |f| {
            serde_json::to_writer_pretty(f, &result)?;
            Ok(())
        })?;
        fs::create_dir(destination)?;
        for name in ["Audio", "Stems.json", "Stems.brotools"] {
            fs::rename(root.join(name), destination.join(name))?;
        }
        Ok(destination.join("Stems.brotools"))
    }
}
