//! CoreMIDI sends notifications on the creating thread's run loop. Keep
//! this client independent of UI lifetime and the audio and MIDI send paths.
use core_foundation::runloop::CFRunLoop;
use coremidi::{AnyObject, Client, Destinations, Notification, NotifyCallback};
use std::{
    collections::{BTreeSet, HashMap},
    sync::{Arc, Mutex},
    thread,
};

use super::lock;

type Removed = Arc<Mutex<BTreeSet<String>>>;
struct Monitor {
    worker: thread::JoinHandle<()>,
    removed: Removed,
}

fn watch(removed: Removed) {
    // A removed endpoint can no longer answer property queries. Save the
    // same unsigned unique ID used by midir while the endpoint still exists.
    let mut ids = Destinations
        .into_iter()
        .filter_map(|port| {
            let id = port.unique_id()?;
            Some((port, id))
        })
        .collect::<HashMap<_, _>>();
    let callback = NotifyCallback::by_ownership(move |event| match event {
        Notification::ObjectRemoved(info) => {
            if let AnyObject::Destination(port) = info.child
                && let Some(id) = ids.remove(&port)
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
                ids.insert(port, id);
            }
        }
        Notification::PropertyChanged(info) => {
            if let AnyObject::Destination(port) = info.object
                && let Some(id) = port.unique_id()
            {
                ids.insert(port, id);
            }
        }
        _ => {}
    });
    if let Ok(_client) = Client::new_with_notifications("Bro Tools MIDI monitor", callback) {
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
    if guard.as_ref().is_none_or(|m| m.worker.is_finished()) {
        let removed = Removed::default();
        let events = removed.clone();
        *guard = thread::Builder::new()
            .name("CoreMIDI monitor".into())
            .spawn(move || watch(events))
            .ok()
            .map(|worker| Monitor { worker, removed });
    }
    gone
}
