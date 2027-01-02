//! CoreMIDI sends notifications on the creating thread's run loop. Keep
//! this client independent of UI lifetime and the audio and MIDI send paths.
use core_foundation::runloop::CFRunLoop;
use coremidi::{AnyObject, Client, Destinations, Notification, NotifyCallback};
use std::{
    collections::{BTreeSet, HashMap},
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

use super::lock;

type Removed = Arc<Mutex<BTreeSet<String>>>;
struct Monitor {
    started: Instant,
    worker: thread::JoinHandle<()>,
    removed: Removed,
}

fn watch(removed: Removed) {
    // A removed endpoint can no longer answer property queries. Save the
    // same unsigned unique ID used by midir while the endpoint still exists.
    let snapshot = Arc::new(Mutex::new(HashMap::<coremidi::Destination, u32>::new()));
    let ids = snapshot.clone();
    let callback = NotifyCallback::by_ownership(move |event| match event {
        Notification::ObjectRemoved(info) => {
            if let AnyObject::Destination(port) = info.child
                && let Some(id) = lock(&ids).remove(&port)
            {
                let mut gone = lock(&removed);
                if gone.len() < 4096 {
                    gone.insert(id.to_string());
                }
            }
        }
        Notification::ObjectAdded(info) => {
            if let AnyObject::Destination(port) = info.child
                && let Some(id) = port.unique_id()
            {
                lock(&ids).insert(port, id);
            }
        }
        Notification::PropertyChanged(info) => {
            if let AnyObject::Destination(port) = info.object
                && let Some(id) = port.unique_id()
            {
                lock(&ids).insert(port, id);
            }
        }
        _ => {}
    });
    if let Ok(_client) = Client::new_with_notifications("Bro Tools MIDI monitor", callback) {
        for port in Destinations {
            if let Some(id) = port.unique_id() {
                lock(&snapshot).insert(port, id);
            }
        }
        CFRunLoop::run_current();
    }
}

pub(super) fn departures() -> BTreeSet<String> {
    static MONITOR: Mutex<Option<Monitor>> = Mutex::new(None);
    let mut guard = lock(&MONITOR);
    let gone = guard
        .as_ref()
        .map(|m| std::mem::take(&mut *lock(&m.removed)))
        .unwrap_or_default();
    if guard
        .as_ref()
        .is_none_or(|m| m.worker.is_finished() && m.started.elapsed() >= Duration::from_secs(30))
    {
        let removed = Removed::default();
        let events = removed.clone();
        *guard = thread::Builder::new()
            .name("CoreMIDI monitor".into())
            .spawn(move || watch(events))
            .ok()
            .map(|worker| Monitor {
                worker,
                removed,
                started: Instant::now(),
            });
    }
    gone
}
