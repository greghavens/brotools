//! The other side: what runs in the helper process.
use super::{
    Result, Unit, units,
    wire::{Answer, Ask, GREETING, VERSION},
};
use std::{
    io::{Read, Write},
    sync::mpsc::sync_channel,
    thread,
};

/// The same as `serve`, with the plug-ins for tests alone.
pub fn run(
    from: impl Read + Send + 'static,
    to: impl Write,
    gone: impl FnOnce() + Send + 'static,
) -> Result<()> {
    serve(from, to, gone, |id, _, values| {
        let mut unit = units::open(id)?;
        values.iter().for_each(|&(id, value)| unit.set(id, value));
        Ok(unit)
    })
}
/// Serves one plug-in until `from` ends. That is noticed even while the plug-in
/// hangs, and `gone` is called then. `open` makes the plug-in of a name, for this
/// rate and with its controls at these values.
pub fn serve(
    mut from: impl Read + Send + 'static,
    mut to: impl Write,
    gone: impl FnOnce() + Send + 'static,
    open: impl FnOnce(&str, u32, &[(u32, f64)]) -> Result<Box<dyn Unit>>,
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
    let Ask::Open {
        version,
        rate,
        id,
        values,
    } = asked.recv()??
    else {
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
    let mut unit = match open(&id, rate, &values) {
        Ok(unit) => unit,
        Err(e) => return refuse(&mut to, e.to_string()),
    };
    let latency = unit.latency();
    Answer::Ready {
        version,
        latency,
        knobs: unit.knobs(),
    }
    .write(&mut to)?;
    let mut last = None;
    while let Ok(next) = asked.recv() {
        let mut block = match next? {
            Ask::Audio(block) => block,
            Ask::Set(id, value) => {
                unit.set(id, value);
                continue;
            }
            Ask::Open { .. } => return Err("a second plug-in was asked for".into()),
        };
        // Behind a jump or a gap nothing from before may come out.
        let follows = |(turn, number)| turn == block.turn && block.number == number;
        let next = (block.turn, block.number.wrapping_add(1));
        if last.replace(next).is_some_and(|l| !follows(l)) {
            unit.reset();
        }
        unit.run(&mut block.audio);
        if unit.latency() != latency {
            // From here on the audio is in another place than was prepared for,
            // so none of it goes back.
            Answer::Latency(unit.latency()).write(&mut to)?;
            while asked.recv().is_ok_and(|a| a.is_ok()) {}
            break;
        }
        Answer::Audio(block).write(&mut to)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::{BLOCK, Block, greeted};

    /// What the helper answers to blocks of these numbers and turns, each filled
    /// with its number plus one.
    fn answers(id: &str, blocks: &[(u64, u32)]) -> Vec<Answer> {
        let mut asks = vec![];
        let open = Ask::Open {
            version: VERSION,
            rate: 48_000,
            id: id.into(),
            values: vec![],
        };
        open.write(&mut asks).unwrap();
        for (number, turn) in blocks {
            let block = Block {
                number: *number,
                turn: *turn,
                audio: [[(*number + 1) as f32; 2]; BLOCK],
            };
            Ask::Audio(block).write(&mut asks).unwrap();
        }
        let mut out = vec![];
        // The end of what is asked ends it too.
        let _ = run(std::io::Cursor::new(asks), &mut out, || {});
        let mut from = &out[..];
        greeted(&mut from).unwrap();
        std::iter::from_fn(|| Answer::read(&mut from).ok()).collect()
    }
    #[test]
    fn nothing_comes_out_behind_a_gap_or_a_jump() {
        let id = format!("test/late/{BLOCK}");
        let all = answers(&id, &[(0, 0), (1, 0), (3, 0), (4, 0), (5, 1), (6, 1)]);
        let heard = all[1..].iter().map(|a| match a {
            Answer::Audio(b) => (b.number, b.audio[0][0]),
            _ => panic!("{a:?}"),
        });
        let wanted = [(0, 0.), (1, 0.5), (3, 0.), (4, 2.), (5, 0.), (6, 3.)];
        assert_eq!(heard.collect::<Vec<_>>(), wanted);
    }
    #[test]
    fn no_audio_follows_another_delay() {
        let all = answers("test/shift/2/77", &[(0, 0), (1, 0), (2, 0), (3, 0)]);
        assert_eq!(all.len(), 4, "{all:?}");
        assert!(matches!(all[2], Answer::Audio(b) if b.number == 1));
        assert_eq!(all[3], Answer::Latency(77));
    }
}
