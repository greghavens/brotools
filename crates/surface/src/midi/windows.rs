//! Watch device interfaces, including those returned by WinMM through
//! DRV_QUERYDEVICEINTERFACE. Match only full IDs, never display names.
use super::lock;
use std::{
    collections::BTreeSet,
    sync::Mutex,
    time::{Duration, Instant},
};
use windows::{
    Devices::Enumeration::{
        DeviceInformation, DeviceInformationUpdate, DeviceWatcher, DeviceWatcherStatus,
    },
    Foundation::TypedEventHandler,
};

struct Changes {
    listed: BTreeSet<String>,
    removed: BTreeSet<String>,
}
static CHANGES: Mutex<Changes> = Mutex::new(Changes {
    listed: BTreeSet::new(),
    removed: BTreeSet::new(),
});

fn listen() -> windows::core::Result<DeviceWatcher> {
    let watcher = DeviceInformation::CreateWatcher()?;
    watcher.Added(&TypedEventHandler::<DeviceWatcher, DeviceInformation>::new(
        |_, _| Ok(()),
    ))?;
    watcher.Updated(
        &TypedEventHandler::<DeviceWatcher, DeviceInformationUpdate>::new(|_, _| Ok(())),
    )?;
    watcher.Removed(
        &TypedEventHandler::<DeviceWatcher, DeviceInformationUpdate>::new(move |_, update| {
            let id = update.ok()?.Id()?.to_string_lossy().to_ascii_lowercase();
            let mut changes = lock(&CHANGES);
            if changes.listed.contains(&id) {
                changes.removed.insert(id);
            }
            Ok(())
        }),
    )?;
    watcher.Start()?;
    Ok(watcher)
}

pub(super) fn departures(ports: &[super::Listed]) -> BTreeSet<String> {
    static MONITOR: Mutex<(Option<DeviceWatcher>, Option<Instant>)> = Mutex::new((None, None));
    let mut state = lock(&MONITOR);
    let (monitor, attempt) = &mut *state;
    let gone = {
        let mut changes = lock(&CHANGES);
        changes.listed = ports
            .iter()
            .filter(|p| !p.1.is_empty())
            .map(|p| p.1.to_ascii_lowercase())
            .collect();
        std::mem::take(&mut changes.removed)
    };
    if let Some(m) = monitor {
        if matches!(
            m.Status(),
            Ok(DeviceWatcherStatus::Started | DeviceWatcherStatus::EnumerationCompleted)
        ) {
            return gone;
        }
        let _ = m.Stop();
        *monitor = None;
    }
    if attempt.is_none_or(|when| when.elapsed() >= Duration::from_secs(30)) {
        *attempt = Some(Instant::now());
        *monitor = listen().ok();
    }
    gone
}
