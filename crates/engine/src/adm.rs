//! Files of many channels: a WAV with a channel mask, and a BWF that tells with the
//! Audio Definition Model (ITU-R BS.2076, in the chunks of BS.2088) which channels are
//! the bed and where the objects are at every moment. It is written from the published
//! recommendations. Nothing here renders objects, or belongs to any other product.
use super::*;
use commit::Format;
use mixdown::{MixSource, Mixdown};
use render::{NewFile, Watch};
use std::{
    fmt::Write as _,
    io::{BufReader, Read, Write as _},
    ops::Range,
};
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
    /// Intermediate WAVs for the FLAC encoder must fit the RIFF reader.
    pub allow_rf64: bool,
    /// Expected frame count for headerless stereo float reels.
    pub raw_frames: Option<u64>,
    /// Chunks ahead of the audio.
    pub chunks: Vec<([u8; 4], Vec<u8>)>,
}
/// The RIFF length excludes its signature and size. The data length excludes the
/// pad byte. For RF64, ds64 follows WAVE and adds 36 bytes to the RIFF length.
fn wave_header(
    out: &mut impl std::io::Write,
    chunks: &[u8],
    bytes: u64,
    frames: u64,
    allow_rf64: bool,
) -> Result<()> {
    let whole = bytes
        .checked_add(bytes % 2)
        .and_then(|n| n.checked_add(chunks.len() as u64))
        .and_then(|n| n.checked_add(12))
        .ok_or("WAV length overflow")?;
    let size = if let Ok(short) = u32::try_from(whole) {
        out.write_all(b"RIFF")?;
        out.write_all(&short.to_le_bytes())?;
        out.write_all(b"WAVE")?;
        u32::try_from(bytes)?
    } else {
        if !allow_rf64 {
            return Err(
                "the surround mix is too long for FLAC conversion. Choose WAV for RF64".into(),
            );
        }
        let total = whole.checked_add(36).ok_or("RF64 length overflow")?;
        out.write_all(b"RF64")?;
        out.write_all(&u32::MAX.to_le_bytes())?;
        out.write_all(b"WAVEds64")?;
        out.write_all(&28u32.to_le_bytes())?;
        out.write_all(&total.to_le_bytes())?;
        out.write_all(&bytes.to_le_bytes())?;
        out.write_all(&frames.to_le_bytes())?;
        out.write_all(&0u32.to_le_bytes())?;
        u32::MAX
    };
    out.write_all(chunks)?;
    out.write_all(b"data")?;
    out.write_all(&size.to_le_bytes())?;
    Ok(())
}
#[test]
fn rf64_includes_chunk_sizes_and_odd_audio_padding() -> Result<()> {
    let chunks = b"fmt \0\0\0\0axml\x01\0\0\0x\0";
    let fits = u64::from(u32::MAX) - 1 - 12 - chunks.len() as u64;
    let mut out = Vec::new();
    wave_header(&mut out, chunks, fits, fits / 2, true)?;
    assert_eq!(&out[..4], b"RIFF");
    assert_eq!(&out[4..8], &(u32::MAX - 1).to_le_bytes());
    assert_eq!(&out[8..12], b"WAVE");
    assert_eq!(&out[12..12 + chunks.len()], chunks);
    assert_eq!(&out[out.len() - 4..], &(fits as u32).to_le_bytes());
    for bytes in [fits + 1, 1 << 33] {
        out.clear();
        assert!(wave_header(&mut out, chunks, bytes, bytes / 3, false).is_err());
        assert!(out.is_empty());
        wave_header(&mut out, chunks, bytes, bytes / 3, true)?;
        assert_eq!(&out[..4], b"RF64");
        assert_eq!(&out[4..8], &[255; 4]);
        assert_eq!(&out[8..16], b"WAVEds64");
        assert_eq!(&out[16..20], &28u32.to_le_bytes());
        let whole = out.len() as u64 - 8 + bytes.next_multiple_of(2);
        assert_eq!(&out[20..28], &whole.to_le_bytes());
        assert_eq!(&out[28..36], &bytes.to_le_bytes());
        assert_eq!(&out[36..44], &(bytes / 3).to_le_bytes());
        assert_eq!(&out[44..48], &[0; 4]);
        assert_eq!(&out[48..48 + chunks.len()], chunks);
        assert_eq!(&out[out.len() - 8..out.len() - 4], b"data");
        assert_eq!(&out[out.len() - 4..], &[255; 4]);
    }
    Ok(())
}
enum ReelInput {
    Raw(BufReader<File>),
    Wave(hound::WavIntoSamples<BufReader<File>, f32>),
}
impl ReelInput {
    fn stereo(&mut self) -> Result<Frame> {
        match self {
            Self::Raw(file) => {
                let mut pair = [[0u8; 4]; 2];
                file.read_exact(pair.as_flattened_mut())?;
                Ok(pair.map(f32::from_le_bytes))
            }
            Self::Wave(reel) => {
                let mut next = || reel.next().ok_or("odd render")?.map_err(Error::from);
                Ok([next()?, next()?])
            }
        }
    }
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
    let mut expected = shape.raw_frames;
    for reel in reels {
        if let Some(frames) = shape.raw_frames {
            let file = File::open(reel)?;
            if frames.checked_mul(8) != Some(file.metadata()?.len()) {
                return Err("wrong length for a stereo render".into());
            }
            all.push(ReelInput::Raw(BufReader::new(file)));
        } else {
            let reader = hound::WavReader::open(reel)?;
            let frames = u64::from(reader.duration());
            if reader.spec().channels != 2 || *expected.get_or_insert(frames) != frames {
                return Err("unequal stereo renders".into());
            }
            all.push(ReelInput::Wave(reader.into_samples()));
        }
    }
    let frames = expected.ok_or("no reels to combine")?;
    let size = u64::from(shape.depth.bytes());
    if picks.is_empty() || picks.len() > MOST {
        return Err(format!("a WAV file takes between 1 and {MOST} channels").into());
    }
    let bytes = frames
        .checked_mul(size * picks.len() as u64)
        .ok_or("WAV length overflow")?;
    let float = shape.depth == Depth::Float;
    let align = picks.len() as u16 * size as u16;
    let mut format = Vec::new();
    let plain: u16 = if float { 3 } else { 1 };
    format.extend(shape.mask.map_or(plain, |_| 0xfffe).to_le_bytes());
    format.extend((picks.len() as u16).to_le_bytes());
    format.extend(shape.rate.to_le_bytes());
    format.extend(
        shape
            .rate
            .checked_mul(u32::from(align))
            .ok_or("WAV byte rate overflow")?
            .to_le_bytes(),
    );
    format.extend(align.to_le_bytes());
    format.extend((size as u16 * 8).to_le_bytes());
    if let Some(mask) = shape.mask {
        format.extend(22u16.to_le_bytes());
        format.extend((size as u16 * 8).to_le_bytes());
        format.extend(mask.to_le_bytes());
        format.extend(plain.to_le_bytes());
        format.extend([0, 0, 0, 0, 16, 0, 128, 0, 0, 170, 0, 56, 155, 113]);
    }
    let mut head = b"fmt ".to_vec();
    head.extend((format.len() as u32).to_le_bytes());
    head.extend(format);
    for (name, body) in &shape.chunks {
        head.extend(name);
        head.extend(u32::try_from(body.len())?.to_le_bytes());
        head.extend(body);
        head.resize(head.len().next_multiple_of(2), 0);
    }
    let file = tempfile::NamedTempFile::new_in(folder)?;
    let mut out = BufWriter::new(file.as_file());
    wave_header(&mut out, &head, bytes, frames, shape.allow_rf64)?;
    let mut now = vec![[0f32; 2]; all.len()];
    for n in 0..frames {
        if n.is_multiple_of(1 << 14) {
            watch.go_on()?;
        }
        for (now, reel) in now.iter_mut().zip(&mut all) {
            *now = reel.stereo()?;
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
            (range, &options.folder, true),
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
            allow_rf64: true,
            raw_frames: Some(range.end - range.start),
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
