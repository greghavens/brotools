//! Explicit, local conversion to an editable QuickTime copy. The original is only read.
use super::*;

#[derive(Clone, Copy, PartialEq)]
pub enum Size {
    Original,
    Preview,
}

pub struct Prepared {
    movie: Movie,
    // This private directory is on the destination volume. Dropping an unaccepted
    // conversion removes its output, even if a worker finished during cancellation.
    _folder: tempfile::TempDir,
    destination: PathBuf,
}
impl Prepared {
    pub fn publish(mut self) -> Result<Movie> {
        let staged = tempfile::TempPath::try_from_path(&self.movie.path)?;
        staged.persist_noclobber(&self.destination)?;
        self.movie.path = self.destination;
        Ok(self.movie)
    }
}

/// Refuse any demuxer outside the video import list, including playlists.
fn kind(input: &Path) -> Result<&'static str> {
    let ext = input
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    match ext.to_ascii_lowercase().as_str() {
        "mov" | "mp4" | "m4v" => Ok("mov"),
        "mxf" => Ok("mxf"),
        "avi" => Ok("avi"),
        _ => Err("choose a MOV, MP4, M4V, AVI or MXF file".into()),
    }
}
fn local(path: &Path) -> std::ffi::OsString {
    let mut file = std::ffi::OsString::from("file:");
    file.push(path);
    file
}

pub fn prepare(
    input: &Path,
    destination: &Path,
    size: Size,
    audio: bool,
    stop: &Arc<Stop>,
) -> Result<Prepared> {
    if stop.over.load(Relaxed) {
        return Err("cancelled".into());
    }
    if !input.is_file() {
        return Err("select a movie file".into());
    }
    if !destination
        .extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("mov"))
    {
        return Err("choose a new .mov file".into());
    }
    if destination.try_exists()? {
        return Err("the destination already exists".into());
    }
    let parent = destination
        .parent()
        .ok_or("choose a folder")?
        .canonicalize()?;
    let kind = kind(input)?;
    let mut program = Command::new(ffmpeg().ok_or(MISSING)?);
    let folder = tempfile::tempdir_in(parent)?;
    let path = folder.path().join("pictures.mov");
    program.args([
        "-v",
        "error",
        "-xerror",
        "-n",
        "-nostdin",
        "-nostats",
        "-progress",
        "pipe:1",
        "-max_alloc",
        &LARGE.to_string(),
        "-protocol_whitelist",
        "file,pipe",
        "-threads",
        "2",
        "-f",
        kind,
    ]);
    if kind == "mov" {
        program.args(["-enable_drefs", "0"]);
    }
    program.arg("-i").arg(local(&input.canonicalize()?));
    program.args([
        "-map",
        "0:v:0",
        "-map_metadata",
        "-1",
        "-map_chapters",
        "-1",
        "-write_tmcd",
        "0",
        "-fps_mode",
        "passthrough",
        "-enc_time_base:v",
        "demux",
        "-c:v",
        "png",
        "-pix_fmt",
        "rgba",
        "-threads:v",
        "2",
    ]);
    if size == Size::Preview {
        program.args(["-vf", "scale=-2:min(ih\\,720)"]);
    }
    // A reordered final picture can retain a decode duration that extends
    // beyond the end of the source edit list. Keep its visible duration.
    // Fragmented input and MXF can still require conversion to be read at all.
    let timing = if kind == "mov" {
        open(input).ok().and_then(|m| m.timing)
    } else {
        None
    };
    if let Some(times) = &timing {
        let last = times.boundaries.len() - 2;
        let ticks = times.boundaries[last + 1] - times.boundaries[last];
        let duration = format!(
            r"setts=duration=if(eq(N\,{last})\,round({ticks}/{}/TB)\,DURATION)",
            times.clock
        );
        program.args(["-bsf:v", &duration]);
    }
    // Restore gaps between audio packets instead of pulling later audio forward.
    if audio {
        program.args([
            "-map",
            "0:a:0?",
            "-af",
            "aresample=async=1:min_hard_comp=0.00001",
            "-c:a",
            "pcm_s24le",
        ]);
    } else {
        program.arg("-an");
    }
    program
        .args(["-frames:v", &(MOST + 1).to_string(), "-f", "mov"])
        .arg(local(&path));
    let mut output = stop.start(program)?;
    let mut block = [0u8; 4096];
    loop {
        match stop.waits(|| output.read(&mut block)) {
            Ok(0) => break,
            Ok(_) => {}
            Err(e) => {
                stop.kill();
                return Err(e.into());
            }
        }
    }
    if !stop.ends_well(output, false) || stop.over.load(Relaxed) {
        return Err("ffmpeg could not make a complete optimized movie".into());
    }
    let movie = open(&path)?;
    if let Some(times) = timing {
        let matches = |(i, &ticks): (usize, &u64)| {
            let (at, clock) = match &movie.timing {
                Some(copy) => (u128::from(copy.boundaries[i]), copy.clock),
                None => (i as u128 * u128::from(movie.pace[1]), movie.pace[0]),
            };
            at * u128::from(times.clock) == u128::from(ticks) * u128::from(clock)
        };
        if times.boundaries.len() != movie.count as usize + 1
            || !times.boundaries.iter().enumerate().all(matches)
        {
            return Err("the optimized movie would change the picture times".into());
        }
    }
    if movie.codec != Codec::Png {
        return Err("expected independent PNG pictures".into());
    }
    let mut file = File::options().read(true).write(true).open(&path)?;
    for n in [0, movie.count / 2, movie.count - 1] {
        if stop.over.load(Relaxed) {
            return Err("cancelled".into());
        }
        movie.picture(&mut file, n)?;
    }
    file.sync_all()?;
    Ok(Prepared {
        movie,
        _folder: folder,
        destination: destination.to_owned(),
    })
}

#[test]
fn refuses_unsafe_destinations_and_cancelled_conversions() -> Result<()> {
    assert_eq!(kind(Path::new("source.MXF"))?, "mxf");
    assert_eq!(kind(Path::new("source.mp4"))?, "mov");
    assert!(kind(Path::new("list.m3u8")).is_err());
    let folder = tempfile::tempdir()?;
    let source = folder.path().join("source.mov");
    std::fs::write(&source, b"original")?;
    let stop = Arc::<Stop>::default();
    assert!(
        matches!(prepare(&source,&source,Size::Original,false,&stop),Err(e) if e.to_string().contains("already exists"))
    );
    stop.end();
    let target = folder.path().join("new.mov");
    assert!(
        matches!(prepare(&source,&target,Size::Preview,true,&stop),Err(e) if e.to_string() == "cancelled")
    );
    assert!(!target.exists());
    assert_eq!(std::fs::read(&source)?, b"original");
    Ok(())
}
