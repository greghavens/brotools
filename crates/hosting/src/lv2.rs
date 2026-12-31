//! What the files of an LV2 bundle say of its plug-ins, without loading one.
use super::{
    Result,
    clap::{LONG, MOST},
    turtle::{Facts, Term},
};
use std::{
    collections::BTreeSet,
    io::Read,
    path::{Component, Path, PathBuf},
};

pub const CORE: &str = "http://lv2plug.in/ns/lv2core#";
/// The features that every plug-in is given.
pub const URID_MAP: &str = "http://lv2plug.in/ns/ext/urid#map";
pub const URID_UNMAP: &str = "http://lv2plug.in/ns/ext/urid#unmap";
pub const OPTIONS: &str = "http://lv2plug.in/ns/ext/options#options";
pub const FIXED: &str = "http://lv2plug.in/ns/ext/buf-size#fixedBlockLength";
/// Those that say how it is used, and hold here.
pub const KEPT: [&str; 4] = [
    "http://lv2plug.in/ns/lv2core#hardRTCapable",
    "http://lv2plug.in/ns/lv2core#inPlaceBroken",
    "http://lv2plug.in/ns/ext/buf-size#boundedBlockLength",
    "http://lv2plug.in/ns/ext/buf-size#powerOf2BlockLength",
];
/// The most bytes in the files of one bundle, files, and ports of a plug-in.
const BYTES: u64 = 16 << 20;
const FILES: usize = 256;
const PORTS: usize = 4096;
/// The most room for events that a port can ask for, in bytes.
const EVENTS: usize = 1 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Audio,
    Control,
    /// Control at the rate of audio, which stays at zero here.
    Voltage,
    /// Events, with so much room. None ever come.
    Events(usize),
}
#[derive(Clone, Debug, PartialEq)]
pub struct Port {
    pub kind: Kind,
    pub input: bool,
    pub symbol: String,
    pub name: String,
    pub optional: bool,
    /// It is beside the way of the track.
    pub aside: bool,
    /// It says how late the plug-in is.
    pub latency: bool,
    pub least: f64,
    pub most: f64,
    pub start: f64,
    /// These three are times the sample rate.
    pub rated: bool,
    pub steps: bool,
    pub hidden: bool,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Plugin {
    pub uri: String,
    pub name: String,
    pub vendor: String,
    pub version: String,
    pub library: PathBuf,
    pub instrument: bool,
    /// It rings on for a time that nobody tells.
    pub rings: bool,
    /// Every block has to have the same length.
    pub fixed: bool,
    pub ports: Vec<Port>,
    /// Why it cannot be played here, if so.
    pub not: Option<String>,
}
impl Plugin {
    /// The one or two ports that the track goes through.
    pub fn main(&self, input: bool) -> Vec<usize> {
        let all = self.ports.iter().enumerate();
        let own = all.filter(|(_, p)| p.kind == Kind::Audio && p.input == input && !p.aside);
        own.map(|(n, _)| n).collect()
    }
}

fn core(name: &str) -> String {
    format!("{CORE}{name}")
}
struct Bundle {
    folder: PathBuf,
    facts: Facts,
    read: BTreeSet<PathBuf>,
    bytes: u64,
}
impl Bundle {
    fn open(folder: &Path) -> Result<Self> {
        let mut own = Self {
            folder: folder.into(),
            facts: Facts::default(),
            read: BTreeSet::new(),
            bytes: 0,
        };
        own.file("manifest.ttl")?;
        Ok(own)
    }
    /// A file in the folder. None if this leads anywhere else.
    fn place(&self, name: &str) -> Option<PathBuf> {
        let mut plain = vec![];
        let mut rest = name.as_bytes();
        while let [first, more @ ..] = rest {
            rest = more;
            plain.push(match (first, more) {
                (b'%', [a, b, after @ ..]) => {
                    rest = after;
                    let two = [*a, *b];
                    u8::from_str_radix(std::str::from_utf8(&two).ok()?, 16).ok()?
                }
                _ => *first,
            });
        }
        let path = PathBuf::from(String::from_utf8(plain).ok()?);
        let inside = |c: Component| matches!(c, Component::Normal(_) | Component::CurDir);
        let fits = !path.as_os_str().is_empty() && path.components().all(inside);
        fits.then(|| self.folder.join(path))
    }
    fn file(&mut self, name: &str) -> Result<()> {
        let path = self.place(name).ok_or("a file lies outside the bundle")?;
        if self.read.len() >= FILES || !self.read.insert(path.clone()) {
            return Ok(());
        }
        // Whoever opens a pipe waits for the other end.
        if !std::fs::metadata(&path)?.is_file() {
            return Err(format!("{name} is no file").into());
        }
        let mut text = String::new();
        let left = BYTES - self.bytes;
        let file = std::fs::File::open(&path)?;
        file.take(left + 1).read_to_string(&mut text)?;
        self.bytes += text.len() as u64;
        if self.bytes > BYTES {
            return Err("its files are too large".into());
        }
        let read = self.facts.read(&text);
        read.map_err(|e| format!("{name}, {e}").into())
    }
    fn library(&self, of: &Term) -> Option<PathBuf> {
        let binary = core("binary");
        let mut all = self.facts.of(of, &binary);
        match all.next()? {
            Term::Name(name) => self.place(name),
            _ => None,
        }
    }
}
/// The libraries of the plug-ins in a bundle.
pub fn library(folder: &Path) -> Result<PathBuf> {
    let own = Bundle::open(folder)?;
    let all = own.facts.all_of(&core("Plugin"));
    let mut all = all.iter().filter_map(|p| own.library(p));
    let first = all.next().ok_or("the bundle has no plug-ins")?;
    match first.is_file() {
        true => Ok(first),
        false => Err("the bundle has nothing for this computer".into()),
    }
}
/// All that the bundle has.
pub fn read(folder: &Path) -> Result<Vec<Plugin>> {
    let mut own = Bundle::open(folder)?;
    let all = own.facts.all_of(&core("Plugin"));
    let see = "http://www.w3.org/2000/01/rdf-schema#seeAlso";
    for plugin in all.iter().take(MOST) {
        let more = own.facts.of(plugin, see).cloned().collect::<Vec<_>>();
        for file in more {
            // What lies elsewhere is about something else.
            if let Term::Name(file) = file
                && !file.contains(':')
            {
                own.file(&file)?;
            }
        }
    }
    let known = all.iter().take(MOST).filter_map(|p| plugin(&own, p));
    Ok(known.collect())
}
fn plugin(own: &Bundle, of: &Term) -> Option<Plugin> {
    let Term::Name(uri) = of else { return None };
    let facts = &own.facts;
    let text = |of: &Term, what: &str| -> Option<String> {
        let text = facts.text(of, what)?;
        let plain = text.chars().map(|c| if c.is_control() { ' ' } else { c });
        Some(plain.take(LONG).collect())
    };
    let doap = |name: &str| format!("http://usefulinc.com/ns/doap#{name}");
    let maker = || {
        let project = facts.of(of, "http://lv2plug.in/ns/lv2core#project");
        let all = std::iter::once(of).chain(project);
        let all = all.flat_map(|p| {
            ["maintainer", "developer"].map(|w| facts.of(p, &doap(w)).next().cloned())
        });
        let name = "http://xmlns.com/foaf/0.1/name";
        all.flatten().find_map(|m| text(&m, name))
    };
    let number = |what: &str| text(of, &core(what)).unwrap_or_else(|| "0".into());
    let ports = ports(facts, of);
    let needs = core("requiredFeature");
    let needs = facts.of(of, &needs).filter_map(|t| match t {
        Term::Name(name) => Some(&**name),
        _ => None,
    });
    let needs = needs.collect::<Vec<_>>();
    let offered = [URID_MAP, URID_UNMAP, OPTIONS, FIXED];
    let missing = |n: &&&str| !offered.contains(n) && !KEPT.contains(n);
    let missing = needs.iter().find(missing);
    let is = |kind: &str| facts.is_a(of, &core(kind));
    let mut made = Plugin {
        uri: uri.clone(),
        name: text(of, &doap("name")).unwrap_or_default(),
        vendor: maker().unwrap_or_default(),
        version: format!("{}.{}", number("minorVersion"), number("microVersion")),
        library: own.library(of)?,
        instrument: is("InstrumentPlugin"),
        rings: is("ReverbPlugin") || is("DelayPlugin"),
        fixed: needs.contains(&FIXED),
        ports: vec![],
        not: missing.map(|m| {
            let m = m.chars().take(LONG).collect::<String>();
            format!("it needs {m}, which Bro Tools does not offer")
        }),
    };
    match ports {
        Ok(ports) => made.ports = ports,
        Err(e) => made.not = made.not.or(Some(e.to_string())),
    }
    for (input, name) in [(true, "inputs"), (false, "outputs")] {
        let count = made.main(input).len();
        if made.not.is_none() && !(1..=2).contains(&count) {
            made.not = Some(format!("it has {count} audio {name}, not one or two"));
        }
    }
    Some(made)
}
fn ports(facts: &Facts, of: &Term) -> Result<Vec<Port>> {
    let what = core("port");
    let all = facts.of(of, &what).collect::<Vec<_>>();
    if all.len() > PORTS {
        return Err("it has too many ports".into());
    }
    let mut made = vec![None; all.len()];
    for port in all {
        let number = |what: &str| facts.text(port, what)?.parse::<f64>().ok();
        let index = facts.text(port, &core("index"));
        let index = index.and_then(|n| n.parse::<usize>().ok());
        let place = index.and_then(|n| made.get_mut(n));
        let place = place.filter(|p| p.is_none());
        let place = place.ok_or("its ports are not numbered one by one")?;
        let named = |what: &str, name: &str| {
            let mut all = facts.of(port, what);
            all.any(|t| matches!(t, Term::Name(n) if n == name))
        };
        let property = core("portProperty");
        let is = |name: &str| named(&property, &core(name));
        let meant = core("designation");
        let for_host = |name: &str| named(&meant, &core(name));
        let room = number("http://lv2plug.in/ns/ext/resize-port#minimumSize");
        let room = (room.unwrap_or(0.) as usize).clamp(1 << 16, EVENTS);
        let a = |kind: &str| facts.is_a(port, kind);
        let kinds = [
            (core("AudioPort"), Kind::Audio),
            (core("CVPort"), Kind::Voltage),
            (core("ControlPort"), Kind::Control),
            (
                "http://lv2plug.in/ns/ext/atom#AtomPort".into(),
                Kind::Events(room),
            ),
        ];
        let kind = kinds.into_iter().find(|k| a(&k.0)).map(|k| k.1);
        let (input, output) = (a(&core("InputPort")), a(&core("OutputPort")));
        let symbol = facts.text(port, &core("symbol")).unwrap_or_default();
        let optional = is("connectionOptional");
        let kind = match kind {
            Some(kind) if input != output => kind,
            // It is left alone, wherever it leads.
            _ if optional => Kind::Events(0),
            _ => return Err(format!("nobody knows what its port {symbol} is for").into()),
        };
        let steps = ["toggled", "integer", "enumeration"].map(is);
        let least = number(&core("minimum")).filter(|x| x.is_finite());
        let most = number(&core("maximum")).filter(|x| x.is_finite());
        let start = number(&core("default")).filter(|x| x.is_finite());
        let least = least.unwrap_or(0f64.min(start.unwrap_or(0.)));
        let most = most.unwrap_or(1f64.max(start.unwrap_or(0.)));
        let props = "http://lv2plug.in/ns/ext/port-props#notOnGUI";
        let groups = "http://lv2plug.in/ns/ext/port-groups#sideChainOf";
        let name = facts
            .text(port, &core("name"))
            .unwrap_or_else(|| symbol.clone());
        *place = Some(Port {
            kind,
            input,
            symbol: symbol.chars().take(LONG).collect(),
            name: name
                .chars()
                .filter(|c| !c.is_control())
                .take(LONG)
                .collect(),
            optional,
            aside: is("isSideChain") || facts.of(port, groups).next().is_some(),
            latency: is("reportsLatency") || for_host("latency"),
            least,
            most,
            start: start.unwrap_or(least),
            rated: is("sampleRate"),
            // What is counted out needs not be whole.
            steps: steps[0] || steps[1],
            hidden: named(&property, props) || for_host("enabled") || for_host("freeWheeling"),
        });
    }
    made.into_iter()
        .collect::<Option<Vec<_>>>()
        .ok_or_else(|| "its ports have a gap".into())
}
