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

impl CopyFormat {
    fn encode(self, wav: &NewFile, reserved: &Reserved, watch: &Watch) -> Result<NewFile> {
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
        let mut child = Command::new(program)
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
            .arg(wav.canonicalize()?)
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
        reserved: &Reserved,
        watch: &Watch,
    ) -> Result<()> {
        for i in 0..files.len() {
            let copy = self
                .encode(&files[i], reserved, watch)
                .map_err(|e| discard(files, e))?;
            files.push(copy);
        }
        watch.go_on().map_err(|e| discard(files, e))
    }
}
