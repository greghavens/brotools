//! Files of many channels: a WAV with a channel mask, and a BWF that tells with the
//! Audio Definition Model (ITU-R BS.2076, in the chunks of BS.2088) which channels are
//! the bed and where the objects are at every moment. It is written from the published
//! recommendations. Nothing here renders objects, or belongs to any other product.
use super::*;
use commit::Format;
use mixdown::{MixSource, Mixdown};
use render::{NewFile, Watch};
use std::{fmt::Write as _, io::Write as _, ops::Range};
use surround::{Layout, Position, Speaker, Surround};

/// Most channels in one file.
const MOST: usize = 128;

/// Which side of which stereo reel is a channel.
pub(super) type Pick = (usize, usize);
/// What such a file is like.
pub(super) struct Shape {
    pub rate: u32,
    pub depth: Depth,
    /// The speakers of its channels, if they are nothing else.
    pub mask: Option<u32>,
    /// Chunks ahead of the audio.
    pub chunks: Vec<([u8; 4], Vec<u8>)>,
}
/// Puts these channels into one file, each a side of a reel in float.
pub(super) fn combine(
    folder: &Path,
    reels: &[tempfile::TempPath],
    picks: &[Pick],
    shape: &Shape,
    watch: &Watch,
) -> Result<tempfile::NamedTempFile> {
    let mut all = Vec::new();
    for reel in reels {
        all.push(hound::WavReader::open(reel)?.into_samples::<f32>());
    }
    let frames = all.first().map_or(0, |r| r.len() as u64 / 2);
    let size = u64::from(shape.depth.bytes());
    let bytes = frames * size * picks.len() as u64;
    let extra: u64 = shape.chunks.iter().map(|c| c.1.len() as u64 + 9).sum();
    if picks.is_empty() || picks.len() > MOST || bytes + extra + 100 > u64::from(u32::MAX) {
        return Err("so many channels are too long for one WAV file".into());
    }
    let float = shape.depth == Depth::Float;
    let align = picks.len() as u16 * size as u16;
    let mut format = Vec::new();
    let plain: u16 = if float { 3 } else { 1 };
    format.extend(shape.mask.map_or(plain, |_| 0xfffe).to_le_bytes());
    format.extend((picks.len() as u16).to_le_bytes());
    format.extend(shape.rate.to_le_bytes());
    format.extend((shape.rate * u32::from(align)).to_le_bytes());
    format.extend(align.to_le_bytes());
    format.extend((size as u16 * 8).to_le_bytes());
    if let Some(mask) = shape.mask {
        format.extend(22u16.to_le_bytes());
        format.extend((size as u16 * 8).to_le_bytes());
        format.extend(mask.to_le_bytes());
        format.extend(plain.to_le_bytes());
        format.extend([0, 0, 0, 0, 16, 0, 128, 0, 0, 170, 0, 56, 155, 113]);
    }
    let mut head = b"WAVEfmt ".to_vec();
    head.extend((format.len() as u32).to_le_bytes());
    head.extend(format);
    for (name, body) in &shape.chunks {
        head.extend(name);
        head.extend((body.len() as u32).to_le_bytes());
        head.extend(body);
        head.resize(head.len().next_multiple_of(2), 0);
    }
    head.extend(b"data");
    head.extend((bytes as u32).to_le_bytes());
    let file = tempfile::NamedTempFile::new_in(folder)?;
    let mut out = BufWriter::new(file.as_file());
    out.write_all(b"RIFF")?;
    let whole = head.len() as u64 + bytes.next_multiple_of(2);
    out.write_all(&(whole as u32).to_le_bytes())?;
    out.write_all(&head)?;
    let mut now = vec![[0f32; 2]; all.len()];
    for n in 0..frames {
        if n.is_multiple_of(1 << 14) {
            watch.go_on()?;
        }
        for (now, reel) in now.iter_mut().zip(&mut all) {
            let mut next = || reel.next().ok_or("odd render")?.map_err(Error::from);
            *now = [next()?, next()?];
        }
        for (reel, side) in picks {
            let x = now[*reel][*side];
            let bits = shape.depth.whole(x).map_or(x.to_bits(), |n| n as u32);
            out.write_all(&bits.to_le_bytes()[..size as usize])?;
        }
    }
    if !bytes.is_multiple_of(2) {
        out.write_all(&[0])?;
    }
    out.flush()?;
    drop(out);
    file.as_file().sync_all()?;
    Ok(file)
}
type Error = Box<dyn std::error::Error>;
/// The channels of a layout in the order of a WAV file, and their mask.
pub(super) fn wave_order(layout: Layout) -> (Vec<usize>, u32) {
    let all = layout.speakers();
    let mut order = (0..all.len()).collect::<Vec<_>>();
    order.sort_by_key(|n| all[*n].mask);
    (order, all.iter().map(|s| s.mask).sum())
}

/// One channel of the file.
struct Object {
    name: String,
    how: Surround,
    side: f32,
}
fn clean(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars().filter(|c| !c.is_control()) {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            c => out.push(c),
        }
    }
    out
}
/// Hundred thousandths of a second, as times are written.
fn ticks(frame: u64, rate: u32) -> u64 {
    let rate = u64::from(rate.max(1));
    frame / rate * 100_000 + frame % rate * 100_000 / rate
}
fn written(ticks: u64) -> String {
    let seconds = ticks / 100_000;
    let (h, m, s) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    format!("{h:02}:{m:02}:{s:02}.{:05}", ticks % 100_000)
}
fn time(frame: u64, rate: u32) -> String {
    written(ticks(frame, rate))
}
fn label(s: &Speaker) -> String {
    match s.angles {
        None => "LFE1".into(),
        Some((side, up)) => {
            let level = if up > 0 { 'U' } else { 'M' };
            format!("{level}{side:+04}")
        }
    }
}
impl Object {
    fn at(&self, frame: u64) -> Position {
        let now = self.how.now(frame);
        now.side(now.at, self.side)
    }
    /// Until when each block lasts, and where the object is by then.
    fn blocks(&self, range: &Range<u64>, rate: u32) -> Vec<(u64, Position)> {
        let still = self.at(range.start);
        let mut out = Vec::<(u64, Position)>::new();
        // A block that is too short to be written goes into the one ahead of it.
        let mut push = |to: u64, at: Position| {
            let from = out.last().map_or(range.start, |b| b.0);
            let begins = out.len() == 1;
            match out.last_mut() {
                Some(last) if ticks(to - range.start, rate) == ticks(from - range.start, rate) => {
                    // Where it begins is told by the first one alone.
                    last.1 = if begins { last.1 } else { at };
                }
                _ => out.push((to, at)),
            }
        };
        // A place is reached at the end of its block, so the first one only tells where
        // it begins.
        let step = u64::from(rate / 20).max(1);
        let least = range.start + u64::from(rate.div_ceil(100_000));
        let mut from = range.start;
        for p in self
            .how
            .way()
            .windows(2)
            .filter(|p| self.at(p[0].frame) != self.at(p[1].frame))
        {
            let (first, last) = (p[0].frame.max(range.start), p[1].frame.min(range.end));
            if first >= last {
                continue;
            }
            if first > from || from == range.start {
                from = first.max(least).min(range.end);
                push(from, self.at(first));
            }
            while from < last {
                from = (from + step).min(last);
                push(from, self.at(from));
            }
        }
        if from == range.start {
            return vec![(range.end, still)];
        }
        if from < range.end {
            push(range.end, self.at(range.end));
        }
        // The last one reaches the end, also where that is too near to be written.
        if let Some(last) = out.last_mut() {
            last.0 = range.end;
        }
        out
    }
}
/// The model of a file with this bed ahead of these objects, and its table of channels.
fn model(
    title: &str,
    layout: Layout,
    objects: &[Object],
    range: &Range<u64>,
    rate: u32,
) -> Result<(String, Vec<u8>)> {
    let speakers = layout.speakers();
    let long = time(range.end - range.start, rate);
    let title = clean(title);
    let (mut programme, mut objs, mut packs) = (String::new(), String::new(), String::new());
    let (mut channels, mut streams, mut uids) = (String::new(), String::new(), String::new());
    let mut table = Vec::new();
    let mut count = 0u16;
    // One channel: its format, how it is coded, and its place in the file.
    let mut channel = |id: &str, pack: &str, name: &str| -> Result<String> {
        count += 1;
        let uid = format!("ATU_{count:08X}");
        writeln!(
            streams,
            "<audioStreamFormat audioStreamFormatID=\"AS_{id}\" audioStreamFormatName=\"PCM_{name}\" \
             formatLabel=\"0001\" formatDefinition=\"PCM\">\
             <audioChannelFormatIDRef>AC_{id}</audioChannelFormatIDRef>\
             <audioTrackFormatIDRef>AT_{id}_01</audioTrackFormatIDRef></audioStreamFormat>\n\
             <audioTrackFormat audioTrackFormatID=\"AT_{id}_01\" audioTrackFormatName=\"PCM_{name}\" \
             formatLabel=\"0001\" formatDefinition=\"PCM\">\
             <audioStreamFormatIDRef>AS_{id}</audioStreamFormatIDRef></audioTrackFormat>"
        )?;
        writeln!(
            uids,
            "<audioTrackUID UID=\"{uid}\" sampleRate=\"{rate}\" bitDepth=\"24\">\
             <audioTrackFormatIDRef>AT_{id}_01</audioTrackFormatIDRef>\
             <audioPackFormatIDRef>{pack}</audioPackFormatIDRef></audioTrackUID>"
        )?;
        table.extend(count.to_le_bytes());
        table.extend(uid.as_bytes());
        table.extend(format!("AT_{id}_01{pack}\0").as_bytes());
        Ok(uid)
    };
    // The bed has definitions of its own, so that nothing hangs on a table elsewhere.
    let pack = "AP_00011001";
    let (mut refs, mut own) = (String::new(), String::new());
    for (n, s) in speakers.iter().enumerate() {
        let id = format!("0001{:04X}", 0x1001 + n);
        let uid = channel(&id, pack, s.name)?;
        write!(refs, "<audioTrackUIDRef>{uid}</audioTrackUIDRef>")?;
        write!(
            own,
            "<audioChannelFormatIDRef>AC_{id}</audioChannelFormatIDRef>"
        )?;
        let (side, up) = s.angles.unwrap_or((0, 0));
        let low = match s.angles {
            None => "<frequency typeDefinition=\"lowPass\">120</frequency>",
            Some(_) => "",
        };
        writeln!(
            channels,
            "<audioChannelFormat audioChannelFormatID=\"AC_{id}\" audioChannelFormatName=\"{}\" \
             typeLabel=\"0001\" typeDefinition=\"DirectSpeakers\">{low}\
             <audioBlockFormat audioBlockFormatID=\"AB_{id}_00000001\">\
             <speakerLabel>{}</speakerLabel>\
             <position coordinate=\"azimuth\">{side}.0</position>\
             <position coordinate=\"elevation\">{up}.0</position>\
             <position coordinate=\"distance\">1.0</position>\
             </audioBlockFormat></audioChannelFormat>",
            s.name,
            label(s)
        )?;
    }
    writeln!(
        packs,
        "<audioPackFormat audioPackFormatID=\"{pack}\" audioPackFormatName=\"{}\" \
         typeLabel=\"0001\" typeDefinition=\"DirectSpeakers\">{own}</audioPackFormat>",
        layout.name()
    )?;
    let mut object = |n: usize, name: &str, pack: &str, refs: &str| -> Result<()> {
        write!(
            programme,
            "<audioObjectIDRef>AO_{:04X}</audioObjectIDRef>",
            0x1001 + n
        )?;
        writeln!(
            objs,
            "<audioObject audioObjectID=\"AO_{:04X}\" audioObjectName=\"{name}\" \
             start=\"00:00:00.00000\" duration=\"{long}\">\
             <audioPackFormatIDRef>{pack}</audioPackFormatIDRef>{refs}</audioObject>",
            0x1001 + n
        )?;
        Ok(())
    };
    object(0, "Bed", pack, &refs)?;
    for (n, o) in objects.iter().enumerate() {
        let (id, name) = (format!("0003{:04X}", 0x1001 + n), clean(&o.name));
        let pack = format!("AP_{id}");
        let uid = channel(&id, &pack, &name)?;
        object(
            n + 1,
            &name,
            &pack,
            &format!("<audioTrackUIDRef>{uid}</audioTrackUIDRef>"),
        )?;
        writeln!(
            packs,
            "<audioPackFormat audioPackFormatID=\"{pack}\" audioPackFormatName=\"{name}\" \
             typeLabel=\"0003\" typeDefinition=\"Objects\">\
             <audioChannelFormatIDRef>AC_{id}</audioChannelFormatIDRef></audioPackFormat>"
        )?;
        write!(
            channels,
            "<audioChannelFormat audioChannelFormatID=\"AC_{id}\" audioChannelFormatName=\"{name}\" \
             typeLabel=\"0003\" typeDefinition=\"Objects\">"
        )?;
        let mut from = range.start;
        for (n, (to, at)) in o.blocks(range, rate).into_iter().enumerate() {
            // Both ends are rounded alike, so that the blocks follow each other.
            write!(
                channels,
                "<audioBlockFormat audioBlockFormatID=\"AB_{id}_{:08X}\" rtime=\"{}\" \
                 duration=\"{}\"><cartesian>1</cartesian>\
                 <position coordinate=\"X\">{:.5}</position>\
                 <position coordinate=\"Y\">{:.5}</position>\
                 <position coordinate=\"Z\">{:.5}</position></audioBlockFormat>",
                n + 1,
                time(from - range.start, rate),
                span(from - range.start, to - range.start, rate),
                at.x,
                at.y,
                at.z
            )?;
            from = to;
        }
        writeln!(channels, "</audioChannelFormat>")?;
    }
    let text = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <ebuCoreMain xmlns=\"urn:ebu:metadata-schema:ebuCore_2016\" xml:lang=\"en\">\n\
         <coreMetadata><format><audioFormatExtended version=\"ITU-R_BS.2076-2\">\n\
         <audioProgramme audioProgrammeID=\"APR_1001\" audioProgrammeName=\"{title}\" \
         start=\"00:00:00.00000\" end=\"{long}\">\
         <audioContentIDRef>ACO_1001</audioContentIDRef></audioProgramme>\n\
         <audioContent audioContentID=\"ACO_1001\" audioContentName=\"{title}\">{programme}\
         </audioContent>\n{objs}{packs}{channels}{streams}{uids}\
         </audioFormatExtended></format></coreMetadata></ebuCoreMain>\n"
    );
    let mut chna = [count, count].map(u16::to_le_bytes).concat();
    chna.extend(table);
    Ok((text, chna))
}
/// The time between two frames, as both are written.
fn span(from: u64, to: u64, rate: u32) -> String {
    written(ticks(to, rate) - ticks(from, rate))
}

impl Session {
    /// Writes a wide output as an ADM BWF in 24 bits: the bed of its layout, then each
    /// track that is an object with its positions, one channel for each side.
    pub fn export_adm(
        &self,
        project: &Path,
        pool: &mut MediaPool,
        options: &Mixdown,
        reserved: &Reserved,
        watch: &Watch,
    ) -> Result<Vec<NewFile>> {
        let own = self.hosted(pool, plugins::Use::Print);
        render::whole(Some(watch), || {
            own.adm_once(project, pool, options, reserved, watch)
        })
    }
    fn adm_once(
        &self,
        project: &Path,
        pool: &mut MediaPool,
        options: &Mixdown,
        reserved: &Reserved,
        watch: &Watch,
    ) -> Result<Vec<NewFile>> {
        let base = render::base(&options.name)?;
        let [MixSource::Output(output)] = options.sources[..] else {
            return Err("choose one surround output".into());
        };
        let own = self.outputs.get(output).ok_or("this output is gone")?;
        let layout = own.wide.ok_or("choose a surround output")?;
        let [path, ..] = render::paths(&options.folder, base, "wav");
        render::claim(&path, reserved)?;
        let mut doc = self.clone();
        let mut froms = (0..layout.speakers().len() / 2)
            .map(|k| Some(output + (k + 1) * surround::PAIRS))
            .collect::<Vec<_>>();
        let mut picks = (0..layout.speakers().len())
            .map(|n| (n / 2, n % 2))
            .collect::<Vec<_>>();
        let mut objects = Vec::new();
        for (t, track) in self.tracks.iter().enumerate() {
            let how = track.props.surround.as_deref();
            let how = how.filter(|s| s.object && track.has_place());
            let plays = track.routing.output.as_ref() == Some(&own.name) && self.is_active(t);
            let Some(how) = how.filter(|_| plays) else {
                continue;
            };
            // It is noted by itself on the way to the master, which nobody writes.
            let number = MOST_OUTPUTS + objects.len();
            let into = doc.aside(number);
            let send = surround::whole(track, into);
            doc.tracks[t].routing.sends.push(send);
            // Its part of the LFE is still in the bed, as an object has none.
            if let Some(own) = &mut doc.tracks[t].props.surround {
                own.bare = true;
            }
            let sides: &[f32] = if surround::is_mono(track) {
                &[0.]
            } else {
                &[-1., 1.]
            };
            for (n, side) in sides.iter().enumerate() {
                picks.push((froms.len(), n));
                objects.push(Object {
                    name: match side {
                        s if *s < 0. => format!("{} L", track.name),
                        s if *s > 0. => format!("{} R", track.name),
                        _ => track.name.clone(),
                    },
                    how: how.clone(),
                    side: *side,
                });
            }
            froms.push(Some(number));
        }
        if picks.len() > MOST {
            return Err(format!("a file has {MOST} channels at most").into());
        }
        let range = options.range.clone();
        let (reels, range) = doc.reels(
            project,
            pool,
            &froms,
            (range, &options.folder),
            (watch, None),
        )?;
        let rate = self.sample_rate;
        if ticks(range.end - range.start, rate) == 0 {
            return Err("the selection is too short for the times of an ADM file".into());
        }
        let (mut text, table) = model(base, layout, &objects, &range, rate)?;
        // Some readers stumble over the padding of an odd length.
        if !text.len().is_multiple_of(2) {
            text.push('\n');
        }
        let shape = Shape {
            rate,
            depth: Depth::Int24,
            mask: None,
            chunks: vec![(*b"axml", text.into_bytes()), (*b"chna", table)],
        };
        let file = combine(&options.folder, &reels, &picks, &shape, watch)?;
        render::publish_all(vec![(file.into_temp_path(), path, false)], watch)
    }
}
/// How a wide output is written: to one file, or to one for each channel.
pub(super) fn split(format: Format) -> Result<bool> {
    match format {
        Format::Interleaved => Ok(false),
        Format::MultipleMono => Ok(true),
        Format::Mono => Err("surround cannot be summed to mono. Choose one file, \
                             or a file for each channel"
            .into()),
    }
}
