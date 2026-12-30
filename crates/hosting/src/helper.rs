//! The other side: what runs in the helper process.
use super::{
    Result, units,
    wire::{Answer, Ask, GREETING, VERSION},
};
use std::{
    io::{Read, Write},
    sync::mpsc::sync_channel,
    thread,
};

/// Serves one plug-in until `from` ends. That is noticed even while the plug-in
/// hangs, and `gone` is called then.
pub fn run(
    mut from: impl Read + Send + 'static,
    mut to: impl Write,
    gone: impl FnOnce() + Send + 'static,
) -> Result<()> {
    to.write_all(&GREETING)?;
    to.flush()?;
    // Bro Tools has only so many blocks on their way.
    let (ask, asked) = sync_channel(256);
    thread::Builder::new().name("asks".into()).spawn(move || {
        loop {
            let next = Ask::read(&mut from);
            let end = next.is_err();
            if ask.send(next).is_err() || end {
                break;
            }
        }
        gone();
    })?;
    let Ask::Open { version, rate, id } = asked.recv()?? else {
        return Err("audio came before a plug-in was opened".into());
    };
    let refuse = |to: &mut _, why: String| {
        Answer::Refused(why.clone()).write(to)?;
        Err(why.into())
    };
    if version != VERSION {
        let why = format!("the helper speaks version {VERSION}, not {version}");
        return refuse(&mut to, why);
    }
    if rate == 0 {
        return refuse(&mut to, "there is no rate of zero".into());
    }
    let mut unit = match units::open(&id) {
        Ok(unit) => unit,
        Err(e) => return refuse(&mut to, e.to_string()),
    };
    let mut latency = unit.latency();
    Answer::Ready { version, latency }.write(&mut to)?;
    let mut turn = None;
    while let Ok(next) = asked.recv() {
        let Ask::Audio(mut block) = next? else {
            return Err("a second plug-in was asked for".into());
        };
        if turn.replace(block.turn).is_some_and(|t| t != block.turn) {
            unit.reset();
        }
        unit.run(&mut block.audio);
        Answer::Audio(block).write(&mut to)?;
        if unit.latency() != latency {
            latency = unit.latency();
            Answer::Latency(latency).write(&mut to)?;
        }
    }
    Ok(())
}
