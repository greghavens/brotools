//! Additional listening copies for a finished WAV bounce.
use super::*;
use std::{
    process::{Command, Stdio},
    time::{Duration, Instant},
};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum CopyFormat {
    Mp3,
    Vorbis,
    Aac,
}

pub(super) fn artwork(path: &str) -> Result<Option<Vec<u8>>> {
    use std::io::Read;
    use zune_jpeg::{
        JpegDecoder,
        zune_core::{bytestream::ZCursor, options::DecoderOptions},
    };
    if path.is_empty() {
        return Ok(None);
    }
    let path = std::path::Path::new(path);
    if !path.is_absolute() || !path.is_file() {
        return Err("enter the full path of a JPEG cover file".into());
    }
    const LIMIT: u64 = 8 << 20;
    let mut data = Vec::new();
    std::fs::File::open(path)?
        .take(LIMIT + 1)
        .read_to_end(&mut data)?;
    if data.len() as u64 > LIMIT || !data.starts_with(&[255, 216]) || !data.ends_with(&[255, 217]) {
        return Err("choose a complete JPEG cover up to 8 MiB".into());
    }
    let options = DecoderOptions::default()
        .set_max_width(4096)
        .set_max_height(4096);
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(&data), options);
    decoder
        .decode()
        .map_err(|_| "choose a valid JPEG cover up to 4096 by 4096 pixels")?;
    Ok(Some(data))
}

impl CopyFormat {
    fn encode(
        self,
        wav: &NewFile,
        cover: Option<&[u8]>,
        reserved: &Reserved,
        watch: &Watch,
    ) -> Result<NewFile> {
        watch.go_on()?;
        let program =
            crate::movie::ffmpeg().ok_or("an audio copy needs a local FFmpeg installation")?;
        let (ext, mux, codec) = match self {
            Self::Mp3 => ("mp3", "mp3", "libmp3lame"),
            Self::Vorbis => ("ogg", "ogg", "libvorbis"),
            Self::Aac => ("m4a", "ipod", "aac"),
        };
        let path = wav.with_extension(ext);
        if reserved.contains(&path) || path.try_exists()? {
            return Err(format!("{} is in use", path.display()).into());
        }
        if !wav.ours(wav) {
            return Err("the bounced WAV has changed".into());
        }
        let spec = hound::WavReader::open(wav)?.spec();
        if spec.channels > 2 || !matches!(spec.sample_rate, 44100 | 48000) {
            return Err("listening copies need mono or stereo WAV at 44.1 or 48 kHz".into());
        }
        let folder = tempfile::tempdir_in(path.parent().ok_or("choose a destination")?)?;
        let temp = folder.path().join(format!("audio.{ext}"));
        let title = path.file_stem().unwrap_or_default().to_string_lossy();
        let mut command = Command::new(program);
        command
            .args([
                "-nostdin",
                "-nostats",
                "-v",
                "error",
                "-xerror",
                "-n",
                "-protocol_whitelist",
                "file",
                "-f",
                "wav",
                "-i",
            ])
            .arg(wav.canonicalize()?);
        if let Some(data) = cover {
            if self == Self::Vorbis {
                return Err("JPEG covers require MP3 or AAC".into());
            }
            let path = folder.path().join("cover.jpg");
            std::fs::write(&path, data)?;
            command
                .args([
                    "-protocol_whitelist",
                    "file",
                    "-f",
                    "image2",
                    "-pattern_type",
                    "none",
                    "-c:v",
                    "mjpeg",
                    "-i",
                ])
                .arg(path.canonicalize()?)
                .args([
                    "-map",
                    "1:v:0",
                    "-c:v",
                    "copy",
                    "-disposition:v",
                    "attached_pic",
                ]);
        }
        let mut child = command
            .args([
                "-map",
                "0:a:0",
                "-map_metadata",
                "-1",
                "-metadata",
                &format!("title={title}"),
                "-threads",
                "1",
                "-c:a",
                codec,
                "-b:a",
                "160k",
                "-f",
                mux,
            ])
            .arg(std::path::absolute(&temp)?)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        let began = Instant::now();
        let status = (|| -> Result<_> {
            loop {
                watch.go_on()?;
                if let Some(status) = child.try_wait()? {
                    return Ok(status);
                }
                if began.elapsed() > Duration::from_secs(3600) {
                    return Err("audio encoding timed out".into());
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        })()
        .inspect_err(|_| {
            let _ = child.kill();
            let _ = child.wait();
        })?;
        if !status.success() || temp.metadata()?.len() == 0 {
            return Err(
                format!("FFmpeg could not encode {codec}. Check the installed encoders.").into(),
            );
        }
        watch.go_on()?;
        if !wav.ours(wav) {
            return Err("the bounced WAV changed during encoding".into());
        }
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&temp)?;
        file.sync_all()?;
        tempfile::TempPath::try_from_path(temp)?.persist_noclobber(&path)?;
        Ok(NewFile::made(path, Some(file)))
    }
    pub(super) fn append(
        self,
        files: &mut Vec<NewFile>,
        cover: Option<&[u8]>,
        reserved: &Reserved,
        watch: &Watch,
    ) -> Result<()> {
        for i in 0..files.len() {
            let copy = self
                .encode(&files[i], cover, reserved, watch)
                .map_err(|e| discard(files, e))?;
            files.push(copy);
        }
        watch.go_on().map_err(|e| discard(files, e))
    }
}
