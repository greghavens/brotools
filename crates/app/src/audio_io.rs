//! Control-side CPAL device selection and buffer negotiation.
use super::*;
use cpal::{
    BufferSize, StreamConfig, SupportedBufferSize, SupportedStreamConfig,
    SupportedStreamConfigRange,
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Mutex,
};

type ScanResult = std::result::Result<Found, String>;

/// Most channels offered for selection. ALSA plug-ins claim thousands.
const WIDEST: u16 = 256;

/// The channels in use on a device, counted from zero.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pick {
    pub first: u16,
    pub stereo: bool,
}
impl Pick {
    pub const MAIN: Self = Self {
        first: 0,
        stereo: true,
    };
    pub fn last(self) -> u16 {
        self.first.saturating_add(u16::from(self.stereo))
    }
    /// Every single channel and every odd-even pair of a device this wide.
    pub fn all(channels: u16, mono: bool) -> impl Iterator<Item = Self> {
        let pairs = (0..channels.saturating_sub(1)).step_by(2);
        let singles = 0..if mono { channels } else { 0 };
        let pair = |first| Self {
            first,
            stereo: true,
        };
        let single = |first| Self {
            first,
            stereo: false,
        };
        pairs.map(pair).chain(singles.map(single))
    }
}
impl std::fmt::Display for Pick {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{}", u32::from(self.first) + 1)?;
        if self.stereo {
            write!(f, "–{}", u32::from(self.first) + 2)?;
        }
        Ok(())
    }
}

/// Channel counts of a device. Zero where it has no such direction.
#[derive(Clone, Copy, Default)]
pub struct Width {
    pub input: u16,
    pub output: u16,
}
impl Width {
    fn of(d: &cpal::Device) -> Self {
        let widest = |c: &mut dyn Iterator<Item = u16>| c.max().unwrap_or(0).min(WIDEST);
        Self {
            input: d
                .supported_input_configs()
                .map_or(0, |c| widest(&mut c.map(|c| c.channels()))),
            output: d
                .supported_output_configs()
                .map_or(0, |c| widest(&mut c.map(|c| c.channels()))),
        }
    }
}

pub struct Endpoint {
    pub id: String,
    pub name: String,
    pub input: bool,
    pub output: bool,
    pub width: Width,
    pub offers: Offers,
}
/// What a device says it can do.
#[derive(Default)]
pub struct Offers {
    input: Vec<SupportedStreamConfigRange>,
    output: Vec<SupportedStreamConfigRange>,
}
const RATES: [u32; 6] = [44_100, 48_000, 88_200, 96_000, 176_400, 192_000];
impl Offers {
    fn of(d: &cpal::Device) -> Self {
        let input = d.supported_input_configs().into_iter().flatten();
        let output = d.supported_output_configs().into_iter().flatten();
        Self {
            input: input.collect(),
            output: output.collect(),
        }
    }
    pub fn rates(&self) -> Vec<u32> {
        let has = |rate: &u32| {
            let mut all = self.input.iter().chain(&self.output);
            all.any(|c| (c.min_sample_rate()..=c.max_sample_rate()).contains(rate))
        };
        RATES.into_iter().filter(has).collect()
    }
    /// The smallest and the largest buffer of each kind of stream that tells.
    pub fn blocks(&self) -> BTreeSet<(u32, u32)> {
        let all = self.input.iter().chain(&self.output);
        let known = all.filter_map(|c| match *c.buffer_size() {
            SupportedBufferSize::Range { min, max } => Some((min, max)),
            SupportedBufferSize::Unknown => None,
        });
        known.collect()
    }
}
pub struct Found {
    pub endpoints: Vec<Endpoint>,
    /// What the system would use when nothing is selected.
    pub defaults: Width,
    /// What those offer.
    pub usual: Offers,
    pub skipped: usize,
}

#[derive(Default)]
pub struct Setup {
    pub input: Option<String>,
    pub output: Option<String>,
    /// None leaves the choice to `choose_input` and to the first pair.
    pub input_pick: Option<Pick>,
    pub output_pick: Option<Pick>,
    pub block: Option<u32>,
    pub defaults: Width,
    pub usual: Offers,
    pub endpoints: Vec<Endpoint>,
    /// A scan has finished, so `defaults` and `endpoints` say what there is.
    pub scanned: bool,
    /// Counts the finished scans.
    pub scans: u64,
    pub status: String,
    pub pending: Option<thread::JoinHandle<ScanResult>>,
    /// What devices were called when they were last seen, by their IDs.
    pub names: BTreeMap<String, String>,
    /// Devices that have opened since the system was last asked.
    pub seen: BTreeSet<String>,
}
/// The chosen device is not connected, or switched off.
#[derive(Debug)]
pub struct Gone;
impl std::fmt::Display for Gone {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("the chosen device is not there")
    }
}
impl std::error::Error for Gone {}
/// "1 item", and "2 items".
pub fn counted(count: usize, what: &str) -> String {
    format!("{count} {what}{}", if count == 1 { "" } else { "s" })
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
        width: Width::of(d),
        offers: Offers::of(d),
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
        _ => {
            let host = cpal::default_host();
            let offers = |d: Option<cpal::Device>| d.map(|d| Offers::of(&d)).unwrap_or_default();
            let width = |d: Option<cpal::Device>| d.map_or(Width::default(), |d| Width::of(&d));
            Ok(Found {
                endpoints: entries,
                defaults: Width {
                    input: width(host.default_input_device()).input,
                    output: width(host.default_output_device()).output,
                },
                usual: Offers {
                    input: offers(host.default_input_device()).input,
                    output: offers(host.default_output_device()).output,
                },
                skipped,
            })
        }
    }
}
impl Setup {
    /// Channels of the selected device, zero until a scan has seen it.
    pub fn channels(&self, input: bool) -> u16 {
        self.width(input).unwrap_or(0)
    }
    /// The same, or None if no scan has seen the device.
    pub fn width(&self, input: bool) -> Option<u16> {
        let id = if input { &self.input } else { &self.output };
        let width = match id {
            None => self.scanned.then_some(self.defaults),
            Some(id) => {
                let mut all = self.endpoints.iter();
                all.find(|e| e.id == *id).map(|e| e.width)
            }
        };
        width.map(|w| if input { w.input } else { w.output })
    }
    fn offers(&self, input: bool) -> Option<&Offers> {
        match if input { &self.input } else { &self.output } {
            None => Some(&self.usual),
            Some(id) => Some(&self.endpoints.iter().find(|e| e.id == *id)?.offers),
        }
    }
    /// Whether streams of both selected devices open with this buffer. One that
    /// is unknown, or that cannot run at this rate at all, has no say.
    pub fn takes(&self, block: u32, rate: Option<u32>) -> bool {
        let input = |rate, block| {
            let all = self
                .offers(true)
                .into_iter()
                .flat_map(|o| &o.input)
                .copied();
            choose_input(all, rate, block, self.input_pick, 0).is_some()
        };
        let output = |rate, block| {
            let all = self
                .offers(false)
                .into_iter()
                .flat_map(|o| &o.output)
                .copied();
            choose_output(all, rate, block, self.output_pick).is_some()
        };
        let fits = |rate: u32| {
            (!input(rate, None) || input(rate, Some(block)))
                && (!output(rate, None) || output(rate, Some(block)))
        };
        match rate {
            Some(rate) => fits(rate),
            None => {
                let runs = |r: &u32| input(*r, None) || output(*r, None);
                let mut rates = RATES.into_iter().filter(runs).peekable();
                rates.peek().is_none() || rates.any(fits)
            }
        }
    }
    /// What to call the selected device in a message.
    pub fn called(&self, input: bool) -> String {
        let id = if input { &self.input } else { &self.output };
        self.label(id.as_deref(), input)
    }
    pub fn label(&self, id: Option<&str>, input: bool) -> String {
        let way = if input { "input" } else { "output" };
        let Some(id) = id else {
            return format!("the default {way}");
        };
        format!("{way} {}", self.name(id))
    }
    /// What a device is called, also while it is not there.
    pub fn name<'a>(&'a self, id: &'a str) -> &'a str {
        let known = self.endpoints.iter().find(|e| e.id == id);
        let known = known.map(|e| &e.name).or_else(|| self.names.get(id));
        known.map_or(id, |name| name)
    }
    /// The same for a list. Those that are called alike differ by their IDs.
    pub fn title(&self, id: &str) -> String {
        let name = self.name(id);
        match self.endpoints.iter().any(|e| e.name == name && e.id != id) {
            true => format!("{name} · {id}"),
            false => name.to_owned(),
        }
    }
    /// Whether the chosen device was missing when the system was last asked.
    pub fn misses(&self, input: bool) -> bool {
        let id = if input { &self.input } else { &self.output };
        let listed = |id: &String| self.endpoints.iter().any(|e| e.id == *id);
        let there = |id: &String| self.seen.contains(id) || listed(id);
        self.scanned && id.as_ref().is_some_and(|id| !there(id))
    }
    /// What is kept for the next start.
    pub fn kept(&self) -> [(&'static str, Value); 3] {
        let one = |id: &Option<String>, pick: Option<Pick>| {
            json!({
                "device": id,
                "name": id.as_deref().map(|id| self.name(id)),
                "first_channel": pick.map(|p| p.first),
                "stereo": pick.map(|p| p.stereo),
            })
        };
        [
            ("input", one(&self.input, self.input_pick)),
            ("output", one(&self.output, self.output_pick)),
            ("buffer", json!(self.block)),
        ]
    }
    /// Takes what an earlier run kept. Returns whether that was a device.
    pub fn read(&mut self, kept: &Value) -> bool {
        for (way, id, pick) in [
            ("input", &mut self.input, &mut self.input_pick),
            ("output", &mut self.output, &mut self.output_pick),
        ] {
            let own = &kept[way];
            *id = own["device"].as_str().map(str::to_owned);
            if let (Some(id), Some(name)) = (&id, own["name"].as_str()) {
                self.names.insert(id.clone(), name.to_owned());
            }
            let first = own["first_channel"].as_u64();
            let first = first.and_then(|n| u16::try_from(n).ok());
            let first = first.filter(|n| *n < WIDEST);
            let stereo = own["stereo"].as_bool();
            *pick = first
                .zip(stereo)
                .map(|(first, stereo)| Pick { first, stereo });
        }
        let block = kept["buffer"].as_u64().and_then(|n| u32::try_from(n).ok());
        self.block = block.filter(|n| n.is_power_of_two() && (16..=4096).contains(n));
        self.input.is_some() || self.output.is_some()
    }
    pub fn scan(&mut self) {
        // Listing devices can open them, which no test may do.
        if self.pending.is_some() || cfg!(test) {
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
                Ok(Ok(found)) => {
                    let (count, skipped) = (found.endpoints.len(), found.skipped);
                    let (count, skipped) = (counted(count, "endpoint"), counted(skipped, "ID"));
                    self.status = format!("{count} · {skipped} unavailable");
                    let names = found.endpoints.iter();
                    let names = names.map(|e| (e.id.clone(), e.name.clone()));
                    self.names.extend(names);
                    self.seen.clear();
                    self.endpoints = found.endpoints;
                    self.defaults = found.defaults;
                    self.usual = found.usual;
                    self.scanned = true;
                    self.scans += 1;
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
        return known().recall(id).ok_or_else(|| Gone.into());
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

/// Both directions of one piece of hardware share its converter clock. Other
/// names, such as ALSA's default, can hide two devices behind one.
pub fn one_clock(input: &str, output: &str) -> bool {
    input == output && (!input.starts_with("alsa:") || input.contains("hw:"))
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
        SampleFormat::F32 => 4,
        SampleFormat::F64 => 3,
        SampleFormat::I32 => 2,
        SampleFormat::I24 => 1,
        _ => 0,
    }
}
fn readable(format: SampleFormat) -> bool {
    use SampleFormat::{F32, F64, I16, I24, I32};
    matches!(format, F32 | F64 | I32 | I24 | I16)
}
fn usable(
    configs: impl Iterator<Item = SupportedStreamConfigRange>,
    rate: u32,
    block: Option<u32>,
) -> impl Iterator<Item = SupportedStreamConfig> {
    configs
        .filter_map(move |c| c.try_with_sample_rate(rate))
        .filter(|c| readable(c.sample_format()))
        .filter(move |c| accepts(c, block))
}
/// The narrowest layout that has the picked channels. Interfaces often offer
/// all of their channels or nothing. Without a pick, one speaker will do.
pub fn choose_output(
    configs: impl Iterator<Item = SupportedStreamConfigRange>,
    rate: u32,
    block: Option<u32>,
    pick: Option<Pick>,
) -> Option<SupportedStreamConfig> {
    let last = pick.unwrap_or(Pick::MAIN).last();
    usable(configs, rate, block)
        .filter(|c| c.channels() > last || pick.is_none() && c.channels() == 1)
        .max_by_key(|c| {
            let width = c.channels();
            let precision = precision(c.sample_format());
            (width > last, std::cmp::Reverse(width), precision)
        })
}
/// The layout to open and the channels to keep. Without a pick, a device
/// records the way it presents itself, up to its first pair.
pub fn choose_input(
    configs: impl Iterator<Item = SupportedStreamConfigRange>,
    rate: u32,
    block: Option<u32>,
    pick: Option<Pick>,
    natural: u16,
) -> Option<(SupportedStreamConfig, Pick)> {
    let config = usable(configs, rate, block)
        .filter(|c| c.channels() > pick.map_or(0, Pick::last))
        .max_by_key(|c| {
            (
                c.channels() == natural,
                precision(c.sample_format()),
                std::cmp::Reverse(c.channels()),
            )
        })?;
    let pick = pick.unwrap_or(Pick {
        first: 0,
        stereo: config.channels() > 1,
    });
    Some((config, pick))
}
/// The layout that reaches the highest of these channels it can. It has `must`
/// in any case.
pub fn choose_reach(
    configs: &[SupportedStreamConfigRange],
    rate: u32,
    block: Option<u32>,
    natural: u16,
    must: Option<u16>,
    wishes: impl IntoIterator<Item = u16>,
) -> Option<SupportedStreamConfig> {
    let wishes = wishes.into_iter().filter(|w| must.is_none_or(|m| *w > m));
    let all = wishes.chain(must).collect::<BTreeSet<_>>();
    all.into_iter().rev().find_map(|first| {
        let pick = Pick {
            first,
            stereo: false,
        };
        let configs = configs.iter().copied();
        choose_input(configs, rate, block, Some(pick), natural).map(|c| c.0)
    })
}
/// Puts a stereo mix onto the picked channels and silences all others.
/// Returns the loudest sample of each side.
pub fn place<T: SizedSample + FromSample<f32>>(
    out: &mut [T],
    channels: usize,
    first: usize,
    mix: &[[f32; 2]],
) -> [f32; 2] {
    let mut peak = [0f32; 2];
    out.fill(T::EQUILIBRIUM);
    let clean = |x: f32| if x.is_finite() { x.clamp(-1., 1.) } else { 0. };
    for (frame, pair) in out.chunks_exact_mut(channels).zip(mix) {
        peak = [0, 1].map(|side| peak[side].max(pair[side].abs()));
        if let [only] = frame {
            *only = T::from_sample(clean((pair[0] + pair[1]) / 2.));
            continue;
        }
        for (spot, x) in frame.iter_mut().skip(first).zip(pair) {
            *spot = T::from_sample(clean(*x));
        }
    }
    peak
}

/// The same with a wish to reach these channels too, as far as the device can.
pub fn choose_wide(
    configs: &[SupportedStreamConfigRange],
    rate: u32,
    block: Option<u32>,
    pick: Option<Pick>,
    reach: &BTreeSet<u16>,
) -> Option<SupportedStreamConfig> {
    let open = |pick| choose_output(configs.iter().copied(), rate, block, pick);
    let last = pick.unwrap_or(Pick::MAIN).last();
    let single = |&first: &u16| Pick {
        first,
        stereo: false,
    };
    let mut wishes = reach.iter().rev().filter(|c| **c > last).map(single);
    wishes.find_map(|w| open(Some(w))).or_else(|| open(pick))
}
/// Adds a pair to these channels of a mix as wide as the device. It is left out
/// if the device lacks any of them.
pub fn add(wide: &mut [f32], channels: usize, to: Pick, frames: impl Iterator<Item = [f32; 2]>) {
    if usize::from(to.last()) >= channels {
        return;
    }
    let first = usize::from(to.first);
    for (spots, x) in wide.chunks_exact_mut(channels).zip(frames) {
        let x = x.map(|x| if x.is_finite() { x } else { 0. });
        if to.stereo {
            spots[first] += x[0];
            spots[first + 1] += x[1];
        } else {
            spots[first] += (x[0] + x[1]) / 2.;
        }
    }
}
/// Sends that mix out.
pub fn send<T: SizedSample + FromSample<f32>>(out: &mut [T], wide: &[f32]) {
    for (spot, x) in out.iter_mut().zip(wide) {
        *spot = T::from_sample(x.clamp(-1., 1.));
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
    fn offers(list: &[(u16, SampleFormat)]) -> std::vec::IntoIter<SupportedStreamConfigRange> {
        let buffer = SupportedBufferSize::Unknown;
        let make = |&(n, f): &_| SupportedStreamConfigRange::new(n, 44100, 96000, buffer, f);
        list.iter().map(make).collect::<Vec<_>>().into_iter()
    }
    const OUTS_3_4: Pick = Pick {
        first: 2,
        stereo: true,
    };
    #[test]
    fn outputs_open_at_whatever_width_reaches_the_pick() {
        use SampleFormat::{F32, I16, I24, U8};
        let open = |list: &[_], pick| {
            choose_output(offers(list), 48000, None, pick)
                .map(|c| (c.channels(), c.sample_format()))
        };
        // Core Audio offers the full width of an interface and nothing else.
        assert_eq!(open(&[(18, F32)], None), Some((18, F32)));
        assert_eq!(open(&[(32, I24)], Some(OUTS_3_4)), Some((32, I24)));
        let many = [(2, F32), (4, I16), (4, F32), (64, F32)];
        assert_eq!(open(&many, None), Some((2, F32)));
        assert_eq!(open(&many, Some(OUTS_3_4)), Some((4, F32)));
        assert_eq!(open(&many[..1], Some(OUTS_3_4)), None);
        // One speaker plays when there is nothing better.
        assert_eq!(open(&[(1, F32), (2, I16)], None), Some((2, I16)));
        assert_eq!(open(&[(1, F32)], None), Some((1, F32)));
        assert_eq!(open(&[(1, F32)], Some(Pick::MAIN)), None);
        assert_eq!(open(&[(2, U8)], None), None);
        assert!(choose_output(offers(&many), 192_000, None, None).is_none());
    }
    #[test]
    fn an_output_opens_as_wide_as_the_outputs_it_can_meet() {
        use SampleFormat::{F32, I16};
        let open = |list: &[_], pick, reach: &[u16]| {
            let configs = offers(list).collect::<Vec<_>>();
            let reach = reach.iter().copied().collect();
            choose_wide(&configs, 48000, None, pick, &reach).map(|c| c.channels())
        };
        let many = [(2, F32), (4, F32), (8, F32)];
        assert_eq!(open(&many, None, &[]), Some(2));
        assert_eq!(open(&many, None, &[0, 1]), Some(2));
        assert_eq!(open(&many, None, &[3]), Some(4));
        assert_eq!(open(&many, None, &[3, 5]), Some(8));
        // One that is nowhere costs neither the others nor the master.
        assert_eq!(open(&many, None, &[3, 40]), Some(4));
        assert_eq!(open(&many, None, &[40]), Some(2));
        assert_eq!(open(&many, Some(OUTS_3_4), &[1]), Some(4));
        assert_eq!(open(&[(1, F32)], None, &[3]), Some(1));
        assert_eq!(open(&[(2, I16)], Some(OUTS_3_4), &[5]), None);
    }
    #[test]
    fn pairs_add_up_on_the_channels_of_a_device() {
        let mut wide = [0.; 8];
        let pick = |first, stereo| Pick { first, stereo };
        let mut lay = |to, x: [f32; 2]| add(&mut wide, 4, to, [x, x].into_iter());
        lay(Pick::MAIN, [0.75, 0.5]);
        lay(pick(1, true), [0.75, -0.25]);
        lay(pick(3, false), [0.5, 0.25]);
        lay(pick(0, true), [f32::NAN, 0.]);
        // Half of a pair is not played.
        lay(pick(3, true), [9., 9.]);
        lay(pick(4, false), [9., 9.]);
        assert_eq!(wide, [0.75, 1.25, -0.25, 0.375].repeat(2)[..]);
        let mut out = [0f32; 8];
        send(&mut out, &wide);
        assert_eq!(out[..4], [0.75, 1., -0.25, 0.375]);
    }
    #[test]
    fn inputs_keep_only_the_picked_channels() {
        use SampleFormat::{F32, I32};
        let open = |list: &[_], pick, natural| {
            choose_input(offers(list), 48000, None, pick, natural).map(|(c, p)| (c.channels(), p))
        };
        let eight = Pick {
            first: 7,
            stereo: false,
        };
        assert_eq!(open(&[(18, I32)], None, 18), Some((18, Pick::MAIN)));
        assert_eq!(open(&[(18, I32)], Some(eight), 18), Some((18, eight)));
        assert_eq!(
            open(&[(4, F32), (8, F32)], Some(eight), 2),
            Some((8, eight))
        );
        assert_eq!(open(&[(4, F32)], Some(eight), 4), None);
        let mono = Pick::default();
        assert_eq!(open(&[(1, F32), (2, F32)], None, 1), Some((1, mono)));
        assert_eq!(open(&[(1, F32), (2, F32)], None, 2), Some((2, Pick::MAIN)));
    }
    #[test]
    fn an_input_opens_as_wide_as_the_wishes_it_can_meet() {
        use SampleFormat::F32;
        let open = |list: &[_], must, wishes: &[u16]| {
            let configs = offers(list).collect::<Vec<_>>();
            let wishes = wishes.iter().copied();
            choose_reach(&configs, 48000, None, 2, must, wishes).map(|c| c.channels())
        };
        let both = [(2, F32), (4, F32)];
        assert_eq!(open(&both, Some(0), &[]), Some(2));
        assert_eq!(open(&both, Some(0), &[3]), Some(4));
        // A channel that is nowhere costs none of the others.
        assert_eq!(open(&both, Some(0), &[7, 3, 1]), Some(4));
        assert_eq!(open(&both, None, &[7, 1]), Some(2));
        assert_eq!(open(&both, None, &[7]), None);
        assert_eq!(open(&both, Some(7), &[1]), None);
    }
    #[test]
    fn a_mix_lands_on_its_pair_and_nowhere_else() {
        let mix = [[0.5, -0.25], [f32::NAN, 2.]];
        let mut out = [9f32; 8];
        assert_eq!(place(&mut out, 4, 2, &mix), [0.5, 2.]);
        assert_eq!(out, [0., 0., 0.5, -0.25, 0., 0., 0., 1.]);
        let mut out = [1u16; 4];
        place(&mut out, 2, 0, &[[0.; 2]; 2]);
        assert_eq!(out, [32768; 4]);
        let mut out = [9f32; 2];
        place(&mut out, 1, 0, &[[0.5, -0.25], [1., 1.]]);
        assert_eq!(out, [0.125, 1.]);
    }
    #[test]
    fn every_channel_and_pair_can_be_picked() {
        let names = |n, mono| {
            let all = Pick::all(n, mono).map(|p| p.to_string());
            all.collect::<Vec<_>>().join(" ")
        };
        assert_eq!(names(5, true), "1–2 3–4 1 2 3 4 5");
        assert_eq!(names(4, false), "1–2 3–4");
        assert_eq!(names(1, false), "");
        assert_eq!(names(0, true), "");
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
    fn asio_drivers_stay_known_and_cannot_be_mixed() {
        assert!(is_asio("asio:Fireface USB") && !is_asio("alsa:asio"));
        let mut seen = Known(vec![]);
        for (id, device) in [("asio:A", 1), ("wasapi:B", 2), ("asio:A", 3)] {
            seen.remember(id, &device);
        }
        assert_eq!((seen.0.len(), seen.recall("asio:A")), (1, Some(3)));
        assert_eq!(seen.recall("wasapi:B"), None);
        assert!(one_clock("asio:A", "asio:A") && one_clock("alsa:hw:CARD=1", "alsa:hw:CARD=1"));
        assert!(!one_clock("asio:A", "wasapi:A") && !one_clock("alsa:default", "alsa:default"));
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
