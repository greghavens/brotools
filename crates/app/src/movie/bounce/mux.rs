//! QuickTime output with an independent PNG and a matching PCM chunk per
//! picture interval. All offsets point into the same extended-size mdat.
use super::*;
use eframe::icon_data::IconDataExt;
use std::io::{Seek, SeekFrom, Write};

#[derive(Default)]
struct Boxes(Vec<u8>);
impl Boxes {
    fn atom(&mut self, tag: &[u8; 4], write: impl FnOnce(&mut Self)) {
        let pos = self.0.len();
        self.words(&[0]);
        self.0.extend(tag);
        write(self);
        let len = (self.0.len() - pos) as u32;
        self.0[pos..pos + 4].copy_from_slice(&len.to_be_bytes());
    }
    fn words(&mut self, values: &[u32]) {
        self.0.extend(values.iter().flat_map(|x| x.to_be_bytes()));
    }
    fn matrix(&mut self) {
        self.words(&[65536, 0, 0, 0, 65536, 0, 0, 0, 1 << 30]);
    }
}
struct Sample {
    place: u64,
    bytes: u32,
    duration: u32,
    audio: u32,
}
pub(super) struct Mux {
    file: File,
    clock: u32,
    rate: u32,
    size: [u32; 2],
    samples: Vec<Sample>,
    length: u32,
    frames: u32,
}
impl Mux {
    pub fn new(mut file: File, clock: u32, rate: u32, size: [u32; 2]) -> Result<Self> {
        file.write_all(b"\0\0\0\x14ftypqt  \0\0\0\0qt  ")?;
        file.write_all(b"\0\0\0\x01mdat")?;
        file.write_all(&0u64.to_be_bytes())?;
        Ok(Self {
            file,
            clock,
            rate,
            size,
            samples: vec![],
            length: 0,
            frames: 0,
        })
    }
    pub fn add(
        &mut self,
        picture: Picture,
        duration: u32,
        audio: &mut impl Iterator<Item = hound::Result<i32>>,
    ) -> Result<()> {
        if picture.size != self.size {
            return Err("all pictures must have the same dimensions".into());
        }
        if self.samples.len() >= 2_000_000 || u64::from(duration) * 1000 < u64::from(self.clock) {
            return Err(
                "use fewer than two million pictures with cuts at least a millisecond apart".into(),
            );
        }
        let [width, height] = self.size;
        let png = eframe::egui::IconData {
            width,
            height,
            rgba: picture.pixels,
        }
        .to_png_bytes()?;
        let bytes = u32::try_from(png.len())?;
        if bytes > LARGE {
            return Err("a picture is too large for this movie".into());
        }
        let place = self.file.stream_position()?;
        self.file.write_all(&png)?;
        self.length = self.length.checked_add(duration).ok_or("movie too long")?;
        let scaled = u64::from(self.length) * u64::from(self.rate);
        let next = u32::try_from(scaled.div_ceil(u64::from(self.clock)))?;
        let count = next - self.frames;
        self.frames = next;
        let mut pcm = BufWriter::new(&mut self.file);
        for _ in 0..count * 2 {
            let sample = audio.next().ok_or("the mix ended early")??;
            pcm.write_all(&sample.to_be_bytes()[1..])?;
        }
        pcm.flush()?;
        self.samples.push(Sample {
            place,
            bytes,
            duration,
            audio: count,
        });
        Ok(())
    }
    pub fn finish(mut self) -> Result<()> {
        let end = self.file.stream_position()?;
        self.file.seek(SeekFrom::Start(28))?;
        self.file.write_all(&(end - 20).to_be_bytes())?;
        self.file.seek(SeekFrom::Start(end))?;
        let mut boxes = Boxes::default();
        boxes.atom(b"moov", |b| {
            b.atom(b"mvhd", |b| {
                b.words(&[0, 0, 0, self.clock, self.length, 65536, 1 << 24, 0, 0]);
                b.matrix();
                b.words(&[0, 0, 0, 0, 0, 0, 3]);
            });
            self.track(b, true);
            self.track(b, false);
        });
        self.file.write_all(&boxes.0)?;
        self.file.sync_all()?;
        Ok(())
    }
    fn track(&self, b: &mut Boxes, video: bool) {
        let (id, clock, length, kind, volume, [w, h]) = if video {
            (1, self.clock, self.length, b"vide", 0, self.size)
        } else {
            (2, self.rate, self.frames, b"soun", 1 << 24, [0, 0])
        };
        b.atom(b"trak", |b| {
            b.atom(b"tkhd", |b| {
                b.words(&[7, 0, 0, id, 0, self.length, 0, 0, 0, volume]);
                b.matrix();
                b.words(&[w << 16, h << 16]);
            });
            b.atom(b"mdia", |b| {
                b.atom(b"mdhd", |b| b.words(&[0, 0, 0, clock, length, 0]));
                b.atom(b"hdlr", |b| {
                    b.words(&[0]);
                    b.0.extend(b"mhlr");
                    b.0.extend(kind);
                    b.words(&[0, 0, 0, 0]);
                });
                b.atom(b"minf", |b| {
                    if video {
                        b.atom(b"vmhd", |b| b.words(&[1, 0, 0]));
                    } else {
                        b.atom(b"smhd", |b| b.words(&[0, 0]));
                    }
                    b.atom(b"dinf", |b| {
                        b.atom(b"dref", |b| {
                            b.words(&[0, 1]);
                            b.atom(b"url ", |b| b.words(&[1]));
                        })
                    });
                    b.atom(b"stbl", |b| self.table(b, video));
                });
            });
        });
    }
    fn table(&self, b: &mut Boxes, video: bool) {
        let count = self.samples.len() as u32;
        b.atom(b"stsd", |b| {
            b.words(&[0, 1]);
            if video {
                b.atom(b"png ", |b| {
                    let [w, h] = self.size;
                    b.words(&[0, 1, 0, 0, 0, 0, (w << 16) | h, 72 << 16, 72 << 16, 0]);
                    b.0.extend(1u16.to_be_bytes());
                    b.0.extend([0; 32]);
                    b.words(&[0x0020ffff]);
                });
            } else {
                // in24 carries the actual depth. Version 1 keeps the legacy
                // 16-bit and two-byte fields. Each packet carries one three-byte
                // sample per channel, six bytes per stereo frame.
                b.atom(b"in24", |b| {
                    b.words(&[
                        0,
                        1,
                        65536,
                        0,
                        (2 << 16) | 16,
                        0,
                        self.rate << 16,
                        1,
                        3,
                        6,
                        2,
                    ]);
                    b.atom(b"wave", |b| {
                        b.atom(b"frma", |b| b.0.extend(b"in24"));
                        b.atom(b"enda", |b| b.0.extend([0, 0]));
                        b.atom(&[0; 4], |_| {});
                    });
                });
            }
        });
        // Run-length encoding avoids a timing or chunk record per sample.
        let runs = |b: &mut Boxes, time: bool| {
            let mut it = self
                .samples
                .iter()
                .map(|s| if time { s.duration } else { s.audio })
                .enumerate()
                .peekable();
            let start = b.0.len();
            b.words(&[0, 0]);
            let mut rows = 0u32;
            while let Some((i, value)) = it.next() {
                while it.next_if(|(_, n)| *n == value).is_some() {}
                let end = it.peek().map_or(count, |r| r.0 as u32);
                if time {
                    b.words(&[end - i as u32, value]);
                } else {
                    b.words(&[i as u32 + 1, value, 1]);
                }
                rows += 1;
            }
            b.0[start + 4..start + 8].copy_from_slice(&rows.to_be_bytes());
        };
        b.atom(b"stts", |b| {
            if video {
                runs(b, true)
            } else {
                b.words(&[0, 1, self.frames, 1])
            }
        });
        b.atom(b"stsc", |b| {
            if video {
                b.words(&[0, 1, 1, 1, 1])
            } else {
                runs(b, false)
            }
        });
        b.atom(b"stsz", |b| {
            if video {
                b.words(&[0, 0, count]);
                for s in &self.samples {
                    b.words(&[s.bytes]);
                }
            } else {
                b.words(&[0, 6, self.frames]);
            }
        });
        b.atom(b"co64", |b| {
            b.words(&[0, count]);
            for s in &self.samples {
                let at = if video {
                    s.place
                } else {
                    s.place + u64::from(s.bytes)
                };
                b.0.extend(at.to_be_bytes());
            }
        });
    }
}
