//! Print the visible video track with the offline stereo master in a new MOV.
use super::*;
mod mux;
use brotools_engine::{
    Depth, Format, MediaPool, MixSource, Mixdown, NewFile, Quality, Reserved, Session, Video,
    Watch, video::movie_file,
};
use std::{collections::BTreeSet, ops::Range};

/// Boundaries at which the top clip changes. Covered edits don't split pictures.
fn cuts(video: &Video, hz: u32, range: &Range<u64>) -> Vec<(u64, Option<usize>)> {
    let mut edges = vec![];
    for (i, shot) in video.clips.iter().enumerate() {
        let a = shot.start.max(range.start);
        let b = shot.end(hz).min(range.end);
        if a < b {
            edges.extend([(a, true, i), (b, false, i)]);
        }
    }
    edges.sort_unstable();
    let mut stack = BTreeSet::new();
    let mut out = vec![(range.start, None)];
    let mut edges = edges.into_iter().peekable();
    while let Some((at, starts, i)) = edges.next() {
        if starts {
            stack.insert(i);
        } else {
            stack.remove(&i);
        }
        if edges.peek().is_some_and(|e| e.0 == at) || at == range.end {
            continue;
        }
        let top = stack.last().copied().filter(|&i| !video.clips[i].muted);
        if at == range.start {
            out[0].1 = top;
        } else if out.last().is_none_or(|entry| entry.1 != top) {
            out.push((at, top));
        }
    }
    out.push((range.end, None));
    out
}

pub fn write(
    doc: &Session,
    project: &Path,
    pool: &mut MediaPool,
    reserved: &Reserved,
    watch: &Watch,
    destination: &Path,
    range: Range<u64>,
) -> Result<NewFile> {
    watch.go_on()?;
    if !destination
        .extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("mov"))
        || destination.try_exists()?
        || reserved.contains(destination)
    {
        return Err("choose a new .mov file".into());
    }
    let clock = doc.sample_rate;
    let video = doc
        .video
        .as_ref()
        .filter(|v| !v.offline)
        .ok_or("bring a video track online")?;
    video.validate()?;
    if range.is_empty() || range.end - range.start > u64::from(u32::MAX) {
        return Err("choose a shorter, non-empty range".into());
    }
    let cuts = cuts(video, clock, &range);
    let first = cuts
        .iter()
        .find_map(|e| e.1)
        .ok_or("the range has no visible video")?;
    let source = |i: usize| -> Result<Reader> {
        let shot = &video.clips[i];
        let movie = open(&movie_file(&shot.media, project))?;
        if movie.count != shot.whole || movie.pace != shot.pace || movie.timing != shot.timing {
            return Err("the movie timing has changed since import".into());
        }
        if movie.size[0] * movie.size[1] > 16_777_216 {
            return Err("movie bounce supports up to 16 megapixels".into());
        }
        Reader::new(movie, Arc::default())
    };
    let mut reader = source(first)?;
    let size = reader.movie.size;
    let mut current = first;
    let parent = destination.parent().ok_or("choose a folder")?;
    let folder = tempfile::tempdir_in(parent)?;
    let rate = if clock > 65535 { 48000 } else { clock };
    let mix = Mixdown {
        sources: vec![MixSource::Master],
        name: "Master".into(),
        folder: folder.path().into(),
        format: Format::Interleaved,
        depth: Depth::Int24,
        flac: false,
        stems: false,
        range: Some(range.clone()),
        rate: Some((rate, Quality::Best)),
    };
    let made = doc.bounce_mix(project, pool, &mix, reserved, watch)?;
    let [wav] = made.as_slice() else {
        return Err("expected one stereo master".into());
    };
    let sound = hound::WavReader::open(&**wav)?;
    if sound.spec().channels != 2
        || sound.spec().bits_per_sample != 24
        || sound.spec().sample_rate != rate
    {
        return Err("expected a stereo 24-bit mix".into());
    }
    let mut audio = sound.into_samples::<i32>();
    let output = tempfile::NamedTempFile::new_in(folder.path())?;
    let mut mux = mux::Mux::new(output.reopen()?, clock, rate, size)?;
    for pair in cuts.windows(2) {
        let (mut at, visible) = pair[0];
        let end = pair[1].0;
        if let Some(i) = visible
            && current != i
        {
            reader = source(i)?;
            current = i;
        }
        while at < end {
            watch.go_on()?;
            let (picture, next) = if let Some(i) = visible {
                let shot = &video.clips[i];
                let (n, _) = shot.at(at, clock).ok_or("video timing is incomplete")?;
                (reader.decode(n, true)?, end.min(shot.since(n + 1, clock)))
            } else {
                let pixels = [0, 0, 0, 255].repeat((size[0] * size[1]) as usize);
                let next = if end - at > 2 * u64::from(clock) {
                    at + u64::from(clock)
                } else {
                    end
                };
                (Picture { size, pixels }, next)
            };
            if next <= at {
                return Err("invalid video interval".into());
            }
            mux.add(picture, u32::try_from(next - at)?, &mut audio)?;
            at = next;
        }
    }
    if audio.next().is_some() {
        return Err("the audio exceeds the movie duration".into());
    }
    mux.finish()?;
    let copy = open(output.path())?;
    if copy.size != size || copy.sound.is_none() {
        return Err("movie verification failed".into());
    }
    watch.go_on()?;
    let handle = output.persist_noclobber(destination)?;
    Ok(NewFile::made(destination.to_owned(), Some(handle)))
}
