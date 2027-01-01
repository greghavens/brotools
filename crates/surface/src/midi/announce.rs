//! ALSA can reuse client and port numbers between two device scans.
//! Drain the system notifications on the listing thread, never the audio thread.
use alsa::seq::{Addr, EventType, PortCap, PortSubscribe, PortType, Seq};
use std::{collections::BTreeSet, sync::Mutex};

fn listen() -> alsa::Result<Seq> {
    let seq = Seq::open(None, Some(alsa::Direction::Capture), true)?;
    seq.set_client_name(c"Bro Tools MIDI monitor")?;
    let port = seq.create_simple_port(
        c"Monitor",
        PortCap::WRITE | PortCap::NO_EXPORT,
        PortType::APPLICATION,
    )?;
    let sub = PortSubscribe::empty()?;
    sub.set_sender(Addr::system_announce());
    sub.set_dest(Addr {
        client: seq.client_id()?,
        port,
    });
    seq.subscribe_port(&sub)?;
    Ok(seq)
}

pub(super) fn departures() -> BTreeSet<String> {
    static MONITOR: Mutex<Option<Seq>> = Mutex::new(None);
    let mut monitor = super::lock(&MONITOR);
    if monitor.is_none() {
        *monitor = listen().ok();
    }
    let mut gone = BTreeSet::new();
    if let Some(seq) = monitor.as_ref() {
        let mut input = seq.input();
        for _ in 0..4096 {
            let Ok(event) = input.event_input() else {
                break;
            };
            if event.get_type() == EventType::PortExit
                && let Some(addr) = event.get_data::<Addr>()
            {
                gone.insert(format!("{}:{}", addr.client, addr.port));
            }
        }
    }
    gone
}
