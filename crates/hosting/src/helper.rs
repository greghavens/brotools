//! The other side: what runs in the helper process.
use super::{
    Result, Unit, units,
    wire::{Answer, Ask, GREETING, VERSION},
};
use std::{
    io::{Read, Write},
    sync::mpsc::{RecvTimeoutError, sync_channel},
    thread,
    time::{Duration, Instant},
};

/// How often it looks whether the plug-in changed, and has said its state.
const LOOK: Duration = Duration::from_millis(50);
const SOON: Duration = Duration::from_millis(2);
/// A plug-in that changes all the time says its state this often.
const REST: Duration = Duration::from_secs(1);
/// How long the last state is waited for. Bro Tools waits a little longer before
/// it ends the helper.
const LAST: Duration = Duration::from_millis(200);

/// How a plug-in is to be opened.
pub struct Opening<'a> {
    pub name: &'a str,
    pub rate: u32,
    /// What it wants to be given back, before its controls are set.
    pub state: Option<&'a [u8]>,
    pub values: &'a [(u32, f64)],
}
/// The same as `serve`, with the plug-ins for tests alone.
pub fn run(
    from: impl Read + Send + 'static,
    to: impl Write,
    gone: impl FnOnce() + Send + 'static,
) -> Result<()> {
    serve(from, to, gone, |how| {
        let mut unit = units::open(how.name)?;
        if let Some(state) = how.state {
            unit.load(state)?;
        }
        how.values.iter().for_each(|v| unit.set(v.0, v.1));
        Ok(unit)
    })
}
/// The state of the plug-in on its way to Bro Tools. Saying it can take the
/// plug-in a while, and the audio goes on meanwhile.
struct Saving {
    /// The plug-in was asked for it, for this number.
    asked: Option<u64>,
    /// Asked for since then.
    next: Option<u64>,
    /// It changed by itself.
    changed: bool,
    /// It has played. Before that Bro Tools does not listen, and would later take
    /// what it said then for the newest.
    plays: bool,
    last: Option<Instant>,
}
impl Saving {
    fn ask(&mut self, unit: &mut dyn Unit, number: u64) {
        if self.asked.is_some() {
            self.next = self.next.max(Some(number));
        } else {
            unit.save();
            (self.asked, self.changed) = (Some(number), false);
        }
    }
    /// Passes on what is there, and asks for what is due.
    fn look(&mut self, unit: &mut dyn Unit, to: &mut impl Write) -> Result<()> {
        if let Some(number) = self.asked
            && let Some(saved) = unit.saved()
        {
            Answer::Saved(number, saved).write(to)?;
            (self.asked, self.last) = (None, Some(Instant::now()));
            if let Some(number) = self.next.take() {
                self.ask(unit, number);
            }
        }
        self.changed |= self.plays && unit.changed();
        let rested = self.last.is_none_or(|t| t.elapsed() >= REST);
        if self.changed && self.asked.is_none() && rested {
            self.ask(unit, 0);
        }
        Ok(())
    }
    /// The last that it says before the helper ends. Nothing is lost then that the
    /// plug-in told of.
    fn finish(&mut self, unit: &mut dyn Unit, to: &mut impl Write) -> Result<()> {
        let since = Instant::now();
        self.last = None;
        self.look(unit, to)?;
        while self.asked.is_some() && since.elapsed() < LAST {
            thread::sleep(SOON);
            self.last = None;
            self.look(unit, to)?;
        }
        Ok(())
    }
}
/// Serves one plug-in until `from` ends. That is noticed even while the plug-in
/// hangs, and `gone` is called then. It has to leave a plug-in that is well the
/// time to say its state. `open` makes the plug-in.
pub fn serve(
    mut from: impl Read + Send + 'static,
    mut to: impl Write,
    gone: impl FnOnce() + Send + 'static,
    open: impl FnOnce(Opening) -> Result<Box<dyn Unit>>,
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
        state,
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
    let mut unit = match open(Opening {
        name: &id,
        rate,
        state: state.as_deref(),
        values: &values,
    }) {
        Ok(unit) => unit,
        Err(e) => return refuse(&mut to, e.to_string()),
    };
    drop(state);
    let latency = unit.latency();
    Answer::Ready {
        version,
        latency,
        tail: unit.tail(),
        knobs: unit.knobs(),
    }
    .write(&mut to)?;
    let mut last = None;
    let mut saving = Saving {
        asked: None,
        next: None,
        changed: false,
        plays: false,
        last: None,
    };
    loop {
        saving.look(&mut *unit, &mut to)?;
        let wait = if saving.asked.is_some() { SOON } else { LOOK };
        let mut block = match asked.recv_timeout(wait) {
            Ok(Ok(Ask::Audio(block))) => block,
            Ok(Ok(Ask::Set(id, value))) => {
                unit.set(id, value);
                continue;
            }
            Ok(Ok(Ask::Save(number))) => {
                saving.ask(&mut *unit, number);
                continue;
            }
            Ok(Ok(Ask::Load(state))) => {
                unit.load(&state)?;
                continue;
            }
            Ok(Ok(Ask::Open { .. })) => return Err("a second plug-in was asked for".into()),
            Err(RecvTimeoutError::Timeout) => continue,
            // Nobody asks any more.
            Ok(Err(e)) => {
                saving.finish(&mut *unit, &mut to)?;
                return Err(e);
            }
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
        };
        // Behind a jump or a gap nothing from before may come out.
        let follows = |(turn, number)| turn == block.turn && block.number == number;
        let next = (block.turn, block.number.wrapping_add(1));
        if last.replace(next).is_some_and(|l| !follows(l)) {
            unit.reset();
        }
        unit.run(&mut block.audio);
        saving.plays = true;
        if unit.latency() != latency {
            // Bro Tools ends the helper once it hears of it.
            saving.finish(&mut *unit, &mut to)?;
            // From here on the audio is in another place than was prepared for,
            // so none of it goes back.
            Answer::Latency(unit.latency()).write(&mut to)?;
            while asked.recv().is_ok_and(|a| a.is_ok()) {}
            return Ok(());
        }
        Answer::Audio(block).write(&mut to)?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::{BLOCK, Block, Saved, greeted};

    /// What the helper answers to blocks of these numbers and turns, each filled
    /// with its number plus one.
    fn answers(id: &str, blocks: &[(u64, u32)]) -> Vec<Answer> {
        let mut asks = vec![];
        let open = Ask::Open {
            version: VERSION,
            rate: 48_000,
            id: id.into(),
            state: None,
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
    #[test]
    fn a_state_is_said_while_the_audio_goes_on() {
        let say = |id: &str, state: Option<&[u8]>, asks: &[Ask]| {
            let mut all = vec![];
            let open = Ask::Open {
                version: VERSION,
                rate: 48_000,
                id: id.into(),
                state: state.map(Into::into),
                values: vec![],
            };
            open.write(&mut all).unwrap();
            asks.iter().for_each(|a| a.write(&mut all).unwrap());
            let mut out = vec![];
            let _ = run(std::io::Cursor::new(all), &mut out, || {});
            let mut from = &out[..];
            greeted(&mut from).unwrap();
            let all = std::iter::from_fn(|| Answer::read(&mut from).ok());
            all.collect::<Vec<_>>()
        };
        let audio = |number| {
            Ask::Audio(Block {
                number,
                audio: [[1.; 2]; BLOCK],
                ..Block::default()
            })
        };
        let quarter = 0.25f64.to_le_bytes();
        // It has none, it has one, and it was given one. The answer is not lost
        // although nobody asks any more.
        let saves = |all: Vec<Answer>| match all.last() {
            Some(Answer::Saved(number, saved)) => (*number, saved.clone()),
            other => panic!("{other:?}"),
        };
        let own = say("test/half", None, &[audio(0), Ask::Save(1), Ask::Save(2)]);
        assert_eq!(saves(own), (2, Saved::Nothing));
        let own = say("test/learn/1", None, &[audio(0), audio(1)]);
        assert_eq!(saves(own), (0, Saved::State(quarter.into())));
        let own = say("test/learn/9", Some(&quarter), &[audio(0), Ask::Save(7)]);
        assert!(matches!(&own[1], Answer::Audio(b) if b.audio == [[0.25; 2]; BLOCK]));
        assert_eq!(saves(own), (7, Saved::State(quarter.into())));
        let load = [Ask::Load(quarter.into()), audio(0)];
        let own = say("test/learn/9", None, &load);
        assert!(matches!(&own[1], Answer::Audio(b) if b.audio == [[0.25; 2]; BLOCK]));
        // One that has changed as it was opened keeps that to itself until it plays.
        assert_eq!(say("test/large/8", None, &[]).len(), 1);
        let own = say("test/large/8", None, &[Ask::Load(quarter.into()), audio(0)]);
        assert_eq!(saves(own), (0, Saved::State(quarter.into())));
        // One that cannot take it does not play as if nothing were wrong.
        let own = say("test/half", Some(&quarter), &[audio(0)]);
        assert!(matches!(&own[..], [Answer::Refused(_)]), "{own:?}");
        let own = say("test/half", None, &load);
        assert_eq!(own.len(), 1);
    }
}
