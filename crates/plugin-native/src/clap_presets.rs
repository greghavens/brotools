//! CLAP providers can also name directories. Only ask about presets inside the plug-in.
use brotools_hosting::{
    clap::LONG,
    presets::{MOST, Preset},
    wire::SAYS,
};
use clack_extensions::preset_discovery::prelude::*;
use clack_host::prelude::*;
use std::{
    collections::HashSet,
    ffi::{CStr, CString},
    path::Path,
};

#[derive(Default)]
struct Index {
    embedded: bool,
}
impl IndexerImpl for Index {
    fn declare_filetype(&mut self, _: FileType) -> Result<(), HostError> {
        Ok(())
    }
    fn declare_location(&mut self, info: LocationInfo) -> Result<(), HostError> {
        self.embedded |= matches!(info.location, Location::Plugin);
        Ok(())
    }
    fn declare_soundpack(&mut self, _: Soundpack) -> Result<(), HostError> {
        Ok(())
    }
}

struct Item {
    name: String,
    key: Option<CString>,
    matches: bool,
}
struct Names<'a> {
    id: &'a CStr,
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
        if !provider.indexer().embedded {
            continue;
        }
        let mut names = Names {
            id: &id,
            items: vec![],
            room: left,
            valid: false,
            failed: false,
        };
        provider.get_metadata(Location::Plugin, &mut names);
        drop(provider);
        left = names.room;
        if names.failed {
            continue;
        }
        for item in names.items.into_iter().filter(|p| p.matches) {
            if !seen.insert(item.key.clone()) {
                continue;
            }
            let Some(state) = super::host::snapshot(&entry, &id, &host, item.key.as_deref()) else {
                continue;
            };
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
