//! Watch device interfaces, including those returned by WinMM through
//! DRV_QUERYDEVICEINTERFACE. Match only full IDs, never display names.
use super::lock;
use std::{
    collections::BTreeSet,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use windows::{
    Devices::Enumeration::{
        DeviceInformation, DeviceInformationUpdate, DeviceWatcher, DeviceWatcherStatus,
    },
    Foundation::TypedEventHandler,
};

struct Monitor {
    watcher: DeviceWatcher,
    removed: Arc<Mutex<BTreeSet<String>>>,
}

fn listen() -> windows::core::Result<Monitor> {
    let watcher = DeviceInformation::CreateWatcher()?;
    let removed = Arc::new(Mutex::new(BTreeSet::new()));
    let pending = removed.clone();
    watcher.Added(&TypedEventHandler::<DeviceWatcher, DeviceInformation>::new(
        |_, _| Ok(()),
    ))?;
    watcher.Updated(
        &TypedEventHandler::<DeviceWatcher, DeviceInformationUpdate>::new(|_, _| Ok(())),
    )?;
    watcher.Removed(
        &TypedEventHandler::<DeviceWatcher, DeviceInformationUpdate>::new(move |_, update| {
            let id = update.ok()?.Id()?.to_string_lossy();
            let mut gone = lock(&pending);
            if !id.is_empty() && gone.len() < 4096 {
                gone.insert(id.to_ascii_lowercase());
            }
            Ok(())
        }),
    )?;
    watcher.Start()?;
    Ok(Monitor { watcher, removed })
}

pub(super) fn departures() -> BTreeSet<String> {
    static MONITOR: Mutex<(Option<Monitor>, Option<Instant>)> = Mutex::new((None, None));
    let mut state = lock(&MONITOR);
    let (monitor, attempt) = &mut *state;
    let mut gone = BTreeSet::new();
    if let Some(m) = monitor {
        gone = std::mem::take(&mut *lock(&m.removed));
        if matches!(
            m.watcher.Status(),
            Ok(DeviceWatcherStatus::Started | DeviceWatcherStatus::EnumerationCompleted)
        ) {
            return gone;
        }
        let _ = m.watcher.Stop();
        *monitor = None;
    }
    if attempt.is_none_or(|when| when.elapsed() >= Duration::from_secs(30)) {
        *attempt = Some(Instant::now());
        *monitor = listen().ok();
    }
    gone
}
