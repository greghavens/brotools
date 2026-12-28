//! Control-side CPAL device selection and buffer negotiation.
use super::*;
use cpal::{
    BufferSize, StreamConfig, SupportedBufferSize, SupportedStreamConfig,
    SupportedStreamConfigRange,
};
use std::{cmp::Reverse, sync::Mutex};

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

/// ASIO loads one driver at a time, so an open stream hides the other drivers
/// from every scan. Keep the ones already seen. They hold no driver open.
static ASIO: Mutex<Known<cpal::Device>> = Mutex::new(Known(Vec::new()));

struct Known<D>(Vec<(String, D)>);
impl<D: Clone> Known<D> {
    fn remember(&mut self, id: &str, device: &D) {
        if is_asio(id) {
            self.0.retain(|(known, _)| known != id);
            self.0.push((id.to_owned(), device.clone()));
        }
    }
    fn recall(&self, id: &str) -> Option<D> {
        let mut seen = self.0.iter().filter(|(known, _)| known == id);
        seen.next().map(|(_, device)| device.clone())
    }
}
fn known() -> std::sync::MutexGuard<'static, Known<cpal::Device>> {
    ASIO.lock().unwrap_or_else(|e| e.into_inner())
}
fn is_asio(id: &str) -> bool {
    id.split_once(':')
        .is_some_and(|(host, _)| host.eq_ignore_ascii_case("asio"))
}

fn endpoint(id: String, d: &cpal::Device) -> Endpoint {
    Endpoint {
        name: d
            .description()
            .map(|v| v.name().to_owned())
            .unwrap_or_else(|_| id.clone()),
        id,
        input: d.supports_input(),
        output: d.supports_output(),
    }
}

/// Devices of every host this build and computer offer. IDs start with the
/// host, so one interface reached two ways stays two choices.
pub fn enumerate() -> ScanResult {
    let mut entries = vec![];
    let mut skipped = 0;
    let mut failure = None;
    for host in cpal::available_hosts() {
        let devices = cpal::host_from_id(host).and_then(|h| h.devices());
        let devices = match devices {
            Ok(devices) => devices,
            Err(e) => {
                failure = Some(format!("{}: {e}", host.name()));
                continue;
            }
        };
        for d in devices {
            let Ok(id) = d.id() else {
                skipped += 1;
                continue;
            };
            let id = id.to_string();
            known().remember(&id, &d);
            entries.push(endpoint(id, &d));
        }
    }
    for (id, d) in &known().0 {
        if !entries.iter().any(|e| e.id == *id) {
            entries.push(endpoint(id.clone(), d));
        }
    }
    match failure {
        Some(e) if entries.is_empty() => Err(e),
        _ => Ok((entries, skipped)),
    }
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
    if let Some(id) = id {
        let parsed = id.parse::<cpal::DeviceId>()?;
        if let Some(device) = cpal::host_from_id(parsed.host())?.device_by_id(&parsed) {
            known().remember(id, &device);
            return Ok(device);
        }
        return known()
            .recall(id)
            .ok_or_else(|| format!("Selected device unavailable · {id}").into());
    }
    let host = cpal::default_host();
    if input {
        host.default_input_device()
            .ok_or_else(|| "no default input".into())
    } else {
        host.default_output_device()
            .ok_or_else(|| "no default output".into())
    }
}

/// Input and output for one overdub, both found before either opens.
pub fn pair(setup: &Setup) -> Result<(cpal::Device, cpal::Device)> {
    if let (Some(input), Some(output)) = (&setup.input, &setup.output) {
        if input == output {
            let device = resolve(Some(input), true)?;
            return Ok((device.clone(), device));
        }
        if is_asio(input) && is_asio(output) {
            return Err("ASIO runs one driver at a time. Choose the same input and output".into());
        }
    }
    let output = resolve(setup.output.as_deref(), false)?;
    Ok((resolve(setup.input.as_deref(), true)?, output))
}

pub fn precision(format: SampleFormat) -> u8 {
    match format {
        SampleFormat::F32 => 5,
        SampleFormat::F64 => 4,
        SampleFormat::I32 => 3,
        SampleFormat::I24 => 2,
        SampleFormat::I16 => 1,
        _ => 0,
    }
}

/// The best stream with at least `least` channels. Many drivers offer only
/// the full width of the interface, so more channels are always accepted.
pub fn pick(
    configs: impl Iterator<Item = SupportedStreamConfigRange>,
    least: u16,
    preferred: u16,
    rate: u32,
    block: Option<u32>,
) -> Option<SupportedStreamConfig> {
    configs
        .filter(|c| c.channels() >= least && precision(c.sample_format()) > 0)
        .filter_map(|c| c.try_with_sample_rate(rate))
        .filter(|c| accepts(c, block))
        .max_by_key(|c| {
            (
                c.channels() == preferred,
                Reverse(c.channels()),
                precision(c.sample_format()),
            )
        })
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
    #[test]
    fn pick_opens_wide_interfaces_and_prefers_the_native_width() {
        let make = |channels, format| {
            let any = SupportedBufferSize::Unknown;
            SupportedStreamConfigRange::new(channels, 44100, 96000, any, format)
        };
        let width = |list: &[_], least, preferred| {
            let list = list.iter().map(|&(n, format)| make(n, format));
            pick(list, least, preferred, 48000, None).map(|c| (c.channels(), c.sample_format()))
        };
        use SampleFormat::{F32, I16, I24, U8};
        // Core Audio and WASAPI offer only the full width.
        assert_eq!(width(&[(18, F32)], 2, 2), Some((18, F32)));
        let many = [(1, I24), (2, I24), (8, I16), (8, I24), (32, F32)];
        assert_eq!(width(&many, 2, 2), Some((2, I24)));
        assert_eq!(width(&many, 3, 32), Some((32, F32)));
        assert_eq!(width(&many, 3, 2), Some((8, I24)));
        assert_eq!(width(&many, 33, 2), None);
        assert_eq!(width(&[(2, U8)], 1, 2), None);
        assert!(pick([make(2, F32)].into_iter(), 2, 2, 192000, None).is_none());
    }
    #[test]
    fn asio_drivers_stay_known_and_cannot_be_mixed() {
        assert!(is_asio("asio:Fireface USB") && !is_asio("alsa:asio"));
        let mut seen = Known(vec![]);
        for (id, device) in [("asio:A", 1), ("wasapi:B", 2), ("asio:A", 3)] {
            seen.remember(id, &device);
        }
        assert_eq!((seen.0.len(), seen.recall("asio:A")), (1, Some(3)));
        assert_eq!(seen.recall("wasapi:B"), None);
        let setup = Setup {
            input: Some("asio:One".into()),
            output: Some("asio:Two".into()),
            ..Default::default()
        };
        assert!(
            pair(&setup)
                .err()
                .unwrap()
                .to_string()
                .contains("one driver")
        );
    }
}
