//! Discover embedded and file presets in the plug-in helper. Only the state travels home.
use brotools_hosting::{
    clap::LONG,
    presets::{MOST, Preset},
    wire::SAYS,
};
use clack_extensions::preset_discovery::prelude::*;
use clack_host::prelude::*;
use std::{
    collections::{BTreeSet, HashSet},
    ffi::{CStr, CString},
    path::{Path, PathBuf},
};

#[derive(Default)]
struct Index {
    embedded: bool,
    roots: BTreeSet<PathBuf>,
    extensions: HashSet<String>,
    all: bool,
}
impl IndexerImpl for Index {
    fn declare_filetype(&mut self, kind: FileType) -> Result<(), HostError> {
        if self.extensions.len() >= MOST {
            return Err(HostError::Message("too many file types"));
        }
        if let Some(ext) = kind.file_extension.filter(|x| !x.to_bytes().is_empty()) {
            let ext = ext
                .to_str()
                .ok()
                .filter(|s| s.len() <= LONG)
                .ok_or(HostError::Message("invalid extension"))?;
            self.extensions.insert(ext.to_ascii_lowercase());
        } else {
            self.all = true;
        }
        Ok(())
    }
    fn declare_location(&mut self, info: LocationInfo) -> Result<(), HostError> {
        match info.location {
            Location::Plugin => self.embedded = true,
            Location::File { path } => {
                if self.roots.len() >= MOST {
                    return Err(HostError::Message("too many preset locations"));
                }
                if let Some(root) = path
                    .to_str()
                    .ok()
                    .filter(|p| p.len() <= 4096)
                    .map(Path::new)
                    .filter(|p| p.is_absolute())
                {
                    self.roots.insert(root.into());
                }
            }
        }
        Ok(())
    }
    fn declare_soundpack(&mut self, _: Soundpack) -> Result<(), HostError> {
        Ok(())
    }
}

impl Index {
    /// Share both traversal and file budgets across providers, including those
    /// that never return metadata. Do not follow directory or file links.
    fn locations(&self, visits: &mut usize, files: &mut usize) -> Vec<Option<CString>> {
        let mut found = BTreeSet::new();
        if self.embedded {
            found.insert(None);
        }
        let mut pending = self
            .roots
            .iter()
            .take(*visits)
            .cloned()
            .collect::<BTreeSet<_>>();
        *visits -= pending.len();
        while *files != 0
            && let Some(path) = pending.pop_first()
        {
            let Ok(meta) = path.symlink_metadata() else {
                continue;
            };
            if meta.is_dir() && *visits > 0 {
                let Ok(entries) = std::fs::read_dir(&path) else {
                    continue;
                };
                for entry in entries.take(*visits) {
                    *visits -= 1;
                    let Ok(entry) = entry else {
                        continue;
                    };
                    let path = entry.path();
                    if path.as_os_str().len() <= 4096 {
                        pending.insert(path);
                    }
                }
            } else if meta.is_file() {
                let ext = path
                    .extension()
                    .and_then(|e| e.to_str())
                    .unwrap_or_default();
                if !self.all
                    && !self.extensions.is_empty()
                    && !self.extensions.contains(&ext.to_ascii_lowercase())
                {
                    continue;
                }
                if let Some(name) = path.to_str().and_then(|s| CString::new(s).ok()) {
                    found.insert(Some(name));
                    *files -= 1;
                }
            }
        }
        found.into_iter().collect()
    }
}
#[test]
fn declared_files_share_the_scan_budget() -> brotools_hosting::Result<()> {
    let dir = tempfile::tempdir()?;
    let mut index = Index::default();
    for name in ["first.gain", "second.gain"] {
        let path = dir.path().join(name);
        std::fs::write(&path, [])?;
        index.roots.insert(path);
    }
    let (mut visits, mut files) = (2, 1);
    let found = index.locations(&mut visits, &mut files);
    assert_eq!(found.len(), 1);
    assert!(
        found[0]
            .as_ref()
            .unwrap()
            .to_bytes()
            .ends_with(b"first.gain")
    );
    assert!(index.locations(&mut visits, &mut files).is_empty());
    Ok(())
}
fn location(path: Option<&CStr>) -> Location<'_> {
    path.map_or(Location::Plugin, |path| Location::File { path })
}
struct Item {
    name: String,
    key: Option<CString>,
    matches: bool,
}
struct Names<'a> {
    id: &'a CStr,
    fallback: Option<CString>,
    items: Vec<Item>,
    room: usize,
    valid: bool,
    failed: bool,
}
impl MetadataReceiverImpl for Names<'_> {
    fn on_error(&mut self, _: i32, _: Option<&CStr>) {
        self.failed = true
    }
    fn begin_preset(&mut self, name: Option<&CStr>, key: Option<&CStr>) -> Result<(), HostError> {
        self.valid = false;
        if self.room == 0 {
            return Err(HostError::Message("too many presets"));
        }
        self.room -= 1;
        let Some(name) = name
            .or(self.fallback.as_deref())
            .filter(|n| n.to_bytes().len() <= LONG * 4)
            .and_then(|s| s.to_str().ok())
        else {
            return Ok(());
        };
        if name.trim().is_empty()
            || name.chars().count() > LONG
            || name.contains(char::is_control)
            || key.is_some_and(|k| k.to_bytes().len() > 4096)
        {
            return Ok(());
        }
        self.items.push(Item {
            name: name.into(),
            key: key.map(CStr::to_owned),
            matches: false,
        });
        self.valid = true;
        Ok(())
    }
    fn add_plugin_id(&mut self, id: UniversalPluginId) {
        if self.valid
            && id.abi == c"clap"
            && id.id == self.id
            && let Some(last) = self.items.last_mut()
        {
            last.matches = true;
        }
    }
    fn set_soundpack_id(&mut self, _: &CStr) {}
    fn set_flags(&mut self, _: Flags) {}
    fn add_creator(&mut self, _: &CStr) {}
    fn set_description(&mut self, _: &CStr) {}
    fn set_timestamps(&mut self, _: Option<Timestamp>, _: Option<Timestamp>) {}
    fn add_feature(&mut self, _: &CStr) {}
    fn add_extra_info(&mut self, _: &CStr, _: &CStr) {}
}

pub(super) fn of(file: &Path, id: &str) -> brotools_hosting::Result<Vec<Preset>> {
    let entry = super::load::load(file)?;
    let Some(factory): Option<PresetDiscoveryFactory> = entry.get_factory() else {
        return Ok(vec![]);
    };
    let host = super::host::info()?;
    let id = CString::new(id)?;
    let mut presets = vec![];
    let mut seen = HashSet::new();
    // Account for hex-encoded state, escaped names and JSON framing in the helper reply.
    let mut room = SAYS - 64;
    let mut left = MOST;
    let (mut visits, mut files) = (MOST * 8, MOST);
    for desc in factory.provider_descriptors().take(MOST) {
        if left == 0 {
            break;
        }
        let Some(provider_id) = desc.id() else {
            continue;
        };
        let Ok(mut provider) = Provider::instantiate(Index::default(), &entry, provider_id, &host)
        else {
            continue;
        };
        let mut items = Vec::new();
        for path in provider.indexer().locations(&mut visits, &mut files) {
            if left == 0 {
                break;
            }
            let fallback = path
                .as_deref()
                .and_then(|p| p.to_str().ok())
                .and_then(|p| Path::new(p).file_stem())
                .and_then(|s| s.to_str())
                .and_then(|s| CString::new(s).ok());
            let mut names = Names {
                id: &id,
                fallback,
                items: vec![],
                room: left,
                valid: false,
                failed: false,
            };
            provider.get_metadata(location(path.as_deref()), &mut names);
            left = names.room;
            if !names.failed {
                items.extend(
                    names
                        .items
                        .into_iter()
                        .filter(|p| p.matches)
                        .map(|p| (path.clone(), p)),
                );
            }
        }
        drop(provider);
        for (path, item) in items {
            let place = location(path.as_deref());
            if seen.contains(&(path.clone(), item.key.clone())) {
                continue;
            }
            let Some(state) = super::host::snapshot(&entry, &id, &host, place, item.key.as_deref())
            else {
                continue;
            };
            seen.insert((path, item.key));
            let needed = 2 * state.0.len() + 2 * item.name.len() + 64;
            if needed > room {
                continue;
            }
            room -= needed;
            presets.push(Preset {
                name: item.name,
                state: Some(state),
                values: Default::default(),
            });
        }
    }
    Ok(presets)
}
