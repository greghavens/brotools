//! MOTU AVB Datastore API, ext/ibank/<bank>/ch/<channel>.
//! Only contact the address supplied by the operator. No session restore writes.
use serde::Deserialize;
use std::{
    net::SocketAddr,
    thread::{self, JoinHandle},
    time::Duration,
};
use ureq::Agent;

#[derive(Clone, Copy, Debug)]
pub struct Input {
    pub address: SocketAddr,
    /// Zero based, as in the datastore.
    pub bank: u16,
    pub channel: u16,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Settings {
    pub name: String,
    pub pad: Option<bool>,
    pub phantom: Option<bool>,
    pub phase: Option<bool>,
    pub trim: Option<i32>,
    pub range: Option<(i32, i32)>,
}

#[derive(Clone, Copy, Debug)]
pub enum Change {
    Pad(bool),
    Phase(bool),
    Trim(i32),
    /// Only after separate user confirmation for this input.
    Phantom(bool),
}

#[derive(Deserialize)]
struct Reply {
    name: String,
    pad: Option<i32>,
    phase: Option<i32>,
    #[serde(rename = "48V")]
    phantom: Option<i32>,
    trim: Option<i32>,
    #[serde(rename = "trimRange")]
    range: Option<String>,
}

impl Reply {
    fn settings(self) -> Result<Settings, String> {
        let range = if let Some(raw) = self.range {
            let pair = raw
                .split_once(':')
                .and_then(|(lo, hi)| Some((lo.parse::<i32>().ok()?, hi.parse::<i32>().ok()?)));
            Some(
                pair.filter(|(lo, hi)| {
                    lo <= hi && self.trim.is_none_or(|t| (*lo..=*hi).contains(&t))
                })
                .ok_or("Invalid MOTU trim range")?,
            )
        } else {
            None
        };
        let flag = |v: i32| v != 0;
        Ok(Settings {
            name: self.name,
            pad: self.pad.map(flag),
            phantom: self.phantom.map(flag),
            phase: self.phase.map(flag),
            trim: self.trim,
            range,
        })
    }
}

impl Change {
    fn command(self, s: &Settings) -> Result<(&'static str, i32, bool), String> {
        let flag = |key, current: Option<bool>, value: bool| {
            current.map(|v| (key, i32::from(value), v == value))
        };
        match self {
            Self::Pad(v) => flag("pad", s.pad, v),
            Self::Phase(v) => flag("phase", s.phase, v),
            Self::Phantom(v) => flag("48V", s.phantom, v),
            Self::Trim(v) => s
                .trim
                .zip(s.range)
                .filter(|(_, (lo, hi))| (*lo..=*hi).contains(&v))
                .map(|(old, _)| ("trim", v, v == old)),
        }
        .ok_or_else(|| "Unsupported MOTU control or value".into())
    }
}

static ACTIVE: std::sync::Mutex<Vec<SocketAddr>> = std::sync::Mutex::new(Vec::new());
struct Permit(SocketAddr);
impl Permit {
    fn acquire(address: SocketAddr) -> std::io::Result<Self> {
        let mut busy = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
        if busy.len() >= 8 || busy.contains(&address) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::WouldBlock,
                "MOTU adapter busy",
            ));
        }
        busy.push(address);
        Ok(Self(address))
    }
}
impl Drop for Permit {
    fn drop(&mut self) {
        ACTIVE
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|a| *a != self.0);
    }
}
impl Input {
    /// Start a single read or explicit change. Keep only one request in flight
    /// per interface. Join off the audio thread. On error read again before retrying.
    pub fn request(
        self,
        change: Option<Change>,
    ) -> std::io::Result<JoinHandle<Result<Settings, String>>> {
        let permit = Permit::acquire(self.address)?;
        thread::Builder::new()
            .name("MOTU input".into())
            .spawn(move || {
                let _permit = permit;
                self.exchange(change, Duration::from_secs(2))
            })
    }
    fn exchange(self, change: Option<Change>, timeout: Duration) -> Result<Settings, String> {
        let agent: Agent = Agent::config_builder()
            .proxy(None)
            .max_redirects(0)
            .timeout_global(Some(timeout))
            .build()
            .into();
        let url = format!(
            "http://{}/datastore/ext/ibank/{}/ch/{}",
            self.address, self.bank, self.channel
        );
        let read = || -> Result<Settings, String> {
            let mut response = agent.get(&url).call().map_err(|e| e.to_string())?;
            if !response.status().is_success() {
                return Err(format!("MOTU read returned {}", response.status()));
            }
            let bytes = response
                .body_mut()
                .with_config()
                .limit(65536)
                .read_to_vec()
                .map_err(|e| e.to_string())?;
            serde_json::from_slice::<Reply>(&bytes)
                .map_err(|e| e.to_string())?
                .settings()
        };
        let current = read()?;
        let Some(change) = change else {
            return Ok(current);
        };
        let (key, value, already) = change.command(&current)?;
        if already {
            return Ok(current);
        }
        let response = agent
            .post(format!("{url}/{key}"))
            .send_form([("json", format!(r#"{{"value":{value}}}"#))])
            .map_err(|e| e.to_string())?;
        if !response.status().is_success() {
            return Err(format!("MOTU write returned {}", response.status()));
        }
        drop(response);
        let after = read()?;
        if !change.command(&after)?.2 {
            return Err("MOTU readback differs from the requested value".into());
        }
        Ok(after)
    }
}

#[cfg(test)]
mod tests;
