//! Control-side CPAL device selection and buffer negotiation.
use super::*;
use cpal::{BufferSize, StreamConfig, SupportedBufferSize, SupportedStreamConfig};

type ScanResult = std::result::Result<(Vec<Endpoint>, usize), String>;

pub struct Endpoint {
    pub id: String,
    pub name: String,
    pub input: bool,
    pub output: bool,
}

#[derive(Default)]
pub struct Setup {
    pub input: Option<String>,
    pub output: Option<String>,
    pub block: Option<u32>,
    pub endpoints: Vec<Endpoint>,
    pub status: String,
    pub pending: Option<thread::JoinHandle<ScanResult>>,
}

fn enumerate() -> ScanResult {
    let mut entries = vec![];
    let mut skipped = 0;
    for d in cpal::default_host().devices().map_err(|e| e.to_string())? {
        let Ok(id) = d.id() else {
            skipped += 1;
            continue;
        };
        let name = d
            .description()
            .map(|v| v.name().to_owned())
            .unwrap_or_else(|_| id.to_string());
        entries.push(Endpoint {
            id: id.to_string(),
            name,
            input: d.supports_input(),
            output: d.supports_output(),
        });
    }
    Ok((entries, skipped))
}
impl Setup {
    pub fn scan(&mut self) {
        if self.pending.is_some() {
            return;
        }
        match thread::Builder::new()
            .name("audio-devices".into())
            .spawn(enumerate)
        {
            Ok(worker) => {
                self.pending = Some(worker);
                self.status = "Checking devices…".into();
            }
            Err(e) => self.status = e.to_string(),
        }
    }
    pub fn poll(&mut self) {
        if self.pending.as_ref().is_some_and(|p| p.is_finished())
            && let Some(worker) = self.pending.take()
        {
            match worker.join() {
                Ok(Ok((items, skipped))) => {
                    self.status =
                        format!("{} endpoints · {} IDs unavailable", items.len(), skipped);
                    self.endpoints = items;
                }
                Ok(Err(e)) => self.status = e,
                Err(_) => self.status = "Device scan failed".into(),
            }
        }
    }
}

pub fn resolve(id: Option<&str>, input: bool) -> Result<cpal::Device> {
    let host = cpal::default_host();
    if let Some(id) = id {
        let device = host
            .device_by_id(&id.parse()?)
            .ok_or_else(|| format!("Selected device unavailable · {id}"))?;
        return Ok(device);
    }
    if input {
        host.default_input_device()
            .ok_or_else(|| "no default input".into())
    } else {
        host.default_output_device()
            .ok_or_else(|| "no default output".into())
    }
}

pub fn precision(format: SampleFormat) -> u8 {
    match format {
        SampleFormat::F32 => 2,
        SampleFormat::I32 => 1,
        _ => 0,
    }
}

pub fn accepts(config: &SupportedStreamConfig, block: Option<u32>) -> bool {
    let Some(n) = block else { return true };
    (16..=4096).contains(&n)
        && match *config.buffer_size() {
            SupportedBufferSize::Range { min, max } => (min..=max).contains(&n),
            SupportedBufferSize::Unknown => true,
        }
}

pub fn stream_config(config: SupportedStreamConfig, block: Option<u32>) -> StreamConfig {
    StreamConfig {
        channels: config.channels(),
        sample_rate: config.sample_rate(),
        buffer_size: block.map_or(BufferSize::Default, BufferSize::Fixed),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rank_input_precision_independently_of_device_order() {
        use SampleFormat::{F32, I16, I32};
        for formats in [[I16, I32], [I32, I16]] {
            assert_eq!(formats.into_iter().max_by_key(|f| precision(*f)), Some(I32));
        }
        assert!(precision(F32) > precision(I32));
    }
    #[test]
    fn choose_only_supported_blocks_and_preserve_channels_and_rate() {
        let make = |buffer| SupportedStreamConfig::new(2, 96000, buffer, SampleFormat::F32);
        let config = make(SupportedBufferSize::Range { min: 64, max: 512 });
        assert!(accepts(&config, None));
        assert!(!accepts(&config, Some(32)));
        assert!(!accepts(&config, Some(1024)));
        assert!(accepts(&config, Some(64)));
        assert!(accepts(&config, Some(512)));
        let unknown = make(SupportedBufferSize::Unknown);
        assert!(accepts(&unknown, Some(128)));
        assert!(!accepts(&unknown, Some(0)));
        assert_eq!(
            stream_config(config, Some(128)),
            StreamConfig {
                channels: 2,
                sample_rate: 96000,
                buffer_size: BufferSize::Fixed(128)
            }
        );
        assert_eq!(stream_config(config, None).buffer_size, BufferSize::Default);
    }
}
