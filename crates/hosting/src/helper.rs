//! The other side: what runs in the helper process.
use super::{
    Result, Unit,
    clap::{Found, Told},
    units,
    wire::{Answer, Ask, GREETING, Knob, Long, Saved, VERSION, accepted},
};
use brotools_engine::plugins::value_at;
use std::{
    collections::{HashMap, VecDeque},
    io::{Read, Write},
    sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError, sync_channel},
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
pub(crate) const LAST: Duration = Duration::from_millis(1500);
/// Blocks that go ahead of a part of something long, while there are any.
const AHEAD: u32 = 4;

/// What a plug-in tells by itself.
#[derive(Clone, Debug, PartialEq)]
pub enum News {
    /// What it wants to be given back is something else now.
    State,
    Tail(u32),
    /// It has moved a control.
    Moved(u32, f64),
    /// Its controls are others.
    Knobs(Vec<Knob>),
}
/// How a plug-in is to be opened.
pub struct Opening<'a> {
    pub name: &'a str,
    pub rate: u32,
    /// For a file, where nobody waits for the audio.
    pub offline: bool,
    /// What it wants to be given back, before its controls are set.
    pub state: Option<&'a [u8]>,
    /// As they were set, one after the other. See `wire::accepted`.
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
        for (id, value) in accepted(&unit.knobs(), how.values) {
            unit.set(id, value);
        }
        Ok(unit)
    })
}
/// Tells what a file has instead. `look` runs the code of the file, and whatever it
/// does to this process then is the fault of the file. It begins once the other end has
/// heard that this one is up, as a crash can take along what is still on its way.
pub fn tell(mut to: impl Read + Write, look: impl FnOnce() -> Result<Vec<Found>>) -> Result<()> {
    to.write_all(&GREETING)?;
    to.flush()?;
    to.read_exact(&mut [0])?;
    let told = look().map_or_else(|e| Told::Refused(e.to_string()), Told::Found);
    Answer::Told(serde_json::to_vec(&told)?.into()).write(&mut to)
}
/// What is on its way to Bro Tools beside the audio, and is never waited for by it.
#[derive(Default)]
struct Desk {
    /// The plug-in was asked for its state, for this number.
    asked: Option<u64>,
    /// Asked for since then.
    next: Option<u64>,
    /// It changed by itself.
    changed: bool,
    last: Option<Instant>,
    long: VecDeque<Long>,
    /// Blocks since the last part of something long.
    blocks: u32,
    /// The last edit that the plug-in has.
    edit: u64,
    /// Its controls are others.
    others: bool,
}
impl Desk {
    fn ask(&mut self, unit: &mut dyn Unit, number: u64) {
        if self.asked.is_some() {
            self.next = self.next.max(Some(number));
        } else {
            unit.save();
            (self.asked, self.changed) = (Some(number), false);
        }
    }
    fn queue(&mut self, answer: &Answer) -> Result<()> {
        // One that does not fit is left out, and the plug-in goes on.
        match answer.long() {
            Ok(long) => self.long.extend(long),
            Err(e) => eprintln!("brotools helper: {e}"),
        }
        Ok(())
    }
    /// Passes on what the plug-in has done by itself.
    fn hear(&mut self, unit: &mut dyn Unit, to: &mut impl Write) -> Result<()> {
        for news in unit.news() {
            match news {
                News::State => self.changed = true,
                News::Tail(tail) => Answer::Tail(tail).write(to)?,
                News::Moved(id, value) => {
                    self.changed = true;
                    Answer::Moved(id, value, self.edit).write(to)?;
                }
                News::Knobs(knobs) => {
                    self.others = true;
                    self.queue(&Answer::Knobs(knobs))?;
                }
            }
        }
        Ok(())
    }
    /// Takes what is there, and asks for what is due.
    fn look(&mut self, unit: &mut dyn Unit, to: &mut impl Write, rest: Duration) -> Result<()> {
        self.hear(unit, to)?;
        if let Some(number) = self.asked
            && let Some(saved) = unit.saved()
        {
            self.queue(&Answer::Saved(number, saved))?;
            (self.asked, self.last) = (None, Some(Instant::now()));
            if let Some(number) = self.next.take() {
                self.ask(unit, number);
            }
        }
        let rested = self.last.is_none_or(|t| t.elapsed() >= rest);
        // The one before has to be on its way first, or they would pile up.
        if self.changed && self.asked.is_none() && self.long.is_empty() && rested {
            self.ask(unit, 0);
        }
        Ok(())
    }
    /// Sends one part of what is long.
    fn step(&mut self, to: &mut impl Write) -> Result<()> {
        self.blocks = 0;
        if let Some(long) = self.long.front_mut()
            && long.step(to)?
        {
            self.long.pop_front();
        }
        Ok(())
    }
    /// Answers all requests that are there, and says the state a last time. No audio
    /// is taken any more.
    fn close(
        &mut self,
        unit: &mut dyn Unit,
        asks: &Receiver<Result<Ask>>,
        to: &mut impl Write,
    ) -> Result<()> {
        let until = Instant::now() + LAST;
        self.hear(unit, to)?;
        // What is being said by now can be from before the last change.
        self.ask(unit, self.asked.unwrap_or(0));
        self.changed = false;
        loop {
            while let Ok(next) = asks.try_recv() {
                match next {
                    Ok(Ask::Save(number)) => self.ask(unit, number),
                    Ok(_) => {}
                    Err(_) => break,
                }
            }
            self.look(unit, to, Duration::ZERO)?;
            if !self.long.is_empty() {
                self.step(to)?;
            } else if self.asked.is_none() {
                break;
            } else if Instant::now() >= until {
                let why = "the plug-in does not say its state in time";
                let number = self.next.max(self.asked).unwrap_or(0);
                Answer::Saved(number, Saved::Failed(why.into())).write(to)?;
                break;
            } else {
                thread::sleep(SOON);
            }
        }
        Answer::Done.write(to)
    }
}
/// Serves one plug-in until `from` ends. That is noticed even while the plug-in
/// hangs, and `gone` is called then. `open` makes the plug-in.
pub fn serve(
    mut from: impl Read + Send + 'static,
    mut to: impl Write,
    gone: impl FnOnce() + Send + 'static,
    open: impl FnOnce(Opening) -> Result<Box<dyn Unit>>,
) -> Result<()> {
    to.write_all(&GREETING)?;
    to.flush()?;
    // Bro Tools has only so many blocks on their way.
    let (ask, asks) = sync_channel(256);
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
        offline,
        id,
        state,
        values,
    } = asks.recv()??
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
        offline,
        state: state.as_deref(),
        values: &values,
    }) {
        Ok(unit) => unit,
        Err(e) => return refuse(&mut to, e.to_string()),
    };
    drop(state);
    let (latency, mut tail) = (unit.latency(), unit.tail());
    Answer::Ready {
        version,
        latency,
        tail,
        omitted: unit.omitted(),
        knobs: unit.knobs(),
    }
    .write(&mut to)?;
    // Where the moves of a block lead to, by the controls as they are.
    let ranges = |knobs: &[Knob]| {
        let all = knobs.iter().filter(|k| k.kind.automated && !k.kind.shows);
        all.map(|k| (k.id, k.clone())).collect::<HashMap<_, _>>()
    };
    let mut knobs = ranges(&unit.knobs());
    let mut last = None;
    let mut desk = Desk::default();
    let mut played = false;
    loop {
        // Before it plays Bro Tools does not listen, but it can ask.
        if played || desk.asked.is_some() {
            desk.look(&mut *unit, &mut to, REST)?;
        }
        let long = !desk.long.is_empty();
        if long && desk.blocks >= AHEAD {
            desk.step(&mut to)?;
        }
        let next = if long {
            match asks.try_recv() {
                Ok(next) => next,
                Err(TryRecvError::Empty) => {
                    desk.step(&mut to)?;
                    continue;
                }
                Err(TryRecvError::Disconnected) => return Ok(()),
            }
        } else {
            let wait = if desk.asked.is_some() { SOON } else { LOOK };
            match asks.recv_timeout(wait) {
                Ok(next) => next,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => return Ok(()),
            }
        };
        let mut block = match next? {
            Ask::Audio(block) => block,
            Ask::Set(id, value, edit) => {
                unit.set(id, value);
                desk.edit = edit;
                continue;
            }
            Ask::Save(number) => {
                desk.ask(&mut *unit, number);
                continue;
            }
            Ask::End => return desk.close(&mut *unit, &asks, &mut to),
            Ask::Open { .. } => return Err("a second plug-in was asked for".into()),
        };
        // Behind a jump or a gap nothing from before may come out.
        let follows = |(turn, number)| turn == block.turn && block.number == number;
        let next = (block.turn, block.number.wrapping_add(1));
        if last.replace(next).is_some_and(|l| !follows(l)) {
            unit.reset();
        }
        if std::mem::take(&mut desk.others) {
            knobs = ranges(&unit.knobs());
        }
        for &(id, at, spot) in block.rides.all() {
            if let Some(knob) = knobs.get(&id) {
                let [least, most] = knob.range();
                let value = value_at(least, most, knob.kind.steps, spot);
                unit.ride(id, at.into(), knob.fits(value));
            }
        }
        if let Err(e) = unit.run(&mut block.audio) {
            // It cannot go on. A new helper may, and else somebody reads why.
            return refuse(&mut to, e.to_string());
        }
        (played, desk.blocks) = (true, desk.blocks + 1);
        if unit.latency() != latency {
            // From here on the audio is in another place than was prepared for,
            // so none of it goes back.
            Answer::Latency(unit.latency()).write(&mut to)?;
            return desk.close(&mut *unit, &asks, &mut to);
        }
        // Ahead of the sound, so that whoever has the last of that knows of it.
        if unit.tail() != tail {
            tail = unit.tail();
            Answer::Tail(tail).write(&mut to)?;
        }
        Answer::Audio(block).write(&mut to)?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::{BLOCK, Block, Inbox, PART, greeted};

    fn block(number: u64, turn: u32) -> Ask {
        Ask::Audio(Block {
            number,
            turn,
            audio: [[(number + 1) as f32; 2]; BLOCK],
            ..Block::default()
        })
    }
    /// Hands out all that is asked, and then waits a moment before it ends.
    struct Slow(std::io::Cursor<Vec<u8>>, u64);
    impl Read for Slow {
        fn read(&mut self, to: &mut [u8]) -> std::io::Result<usize> {
            let n = self.0.read(to)?;
            if n == 0 {
                thread::sleep(Duration::from_millis(self.1));
            }
            Ok(n)
        }
    }
    /// What the helper answers to these, which come all at once. `wait` milliseconds
    /// later nobody asks any more.
    fn say(id: &str, state: Option<&[u8]>, asks: &[Ask], wait: u64) -> Vec<Answer> {
        let mut all = vec![];
        let open = Ask::Open {
            version: VERSION,
            rate: 48_000,
            offline: false,
            id: id.into(),
            state: state.map(Into::into),
            values: vec![],
        };
        open.write(&mut all).unwrap();
        asks.iter().for_each(|a| a.write(&mut all).unwrap());
        let mut out = vec![];
        let _ = run(Slow(std::io::Cursor::new(all), wait), &mut out, || {});
        let (mut from, mut inbox) = (&out[..], Inbox::default());
        greeted(&mut from).unwrap();
        std::iter::from_fn(|| inbox.read(&mut from).ok()).collect()
    }
    fn saves(all: &[Answer]) -> Vec<(u64, Saved)> {
        let saved = |a: &Answer| match a {
            Answer::Saved(number, saved) => Some((*number, saved.clone())),
            _ => None,
        };
        all.iter().filter_map(saved).collect()
    }
    fn level(x: f64) -> Saved {
        Saved::State(x.to_le_bytes().into())
    }
    #[test]
    fn nothing_comes_out_behind_a_gap_or_a_jump() {
        let id = format!("test/late/{BLOCK}");
        let places = [(0, 0), (1, 0), (3, 0), (4, 0), (5, 1), (6, 1)];
        let all = say(&id, None, &places.map(|(n, t)| block(n, t)), 0);
        let heard = all[1..].iter().map(|a| match a {
            Answer::Audio(b) => (b.number, b.audio[0][0]),
            _ => panic!("{a:?}"),
        });
        let wanted = [(0, 0.), (1, 0.5), (3, 0.), (4, 2.), (5, 0.), (6, 3.)];
        assert_eq!(heard.collect::<Vec<_>>(), wanted);
    }
    #[test]
    fn no_audio_follows_another_delay_but_every_answer_does() {
        let asks = [
            block(0, 0),
            block(1, 0),
            block(2, 0),
            Ask::Save(3),
            block(3, 0),
            Ask::Save(4),
        ];
        let all = say("test/shift/2/77", None, &asks, 0);
        assert!(matches!(&all[2], Answer::Audio(b) if b.number == 1));
        assert_eq!(all[3], Answer::Latency(77));
        assert!(!all[3..].iter().any(|a| matches!(a, Answer::Audio(_))));
        assert_eq!(saves(&all).last(), Some(&(4, Saved::Nothing)));
        assert_eq!(all.last(), Some(&Answer::Done));
        // It has also changed, and takes longer to say it than two looks.
        let asks = [block(0, 0), block(1, 0)];
        let all = say("test/slowshift/1/250", None, &asks, 0);
        assert_eq!(saves(&all), [(0, level(0.25))]);
        assert_eq!(all.last(), Some(&Answer::Done));
    }
    #[test]
    fn the_end_waits_for_the_last_state_but_not_for_ever() {
        let own = say("test/half", None, &[block(0, 0), Ask::Save(2), Ask::End], 0);
        assert!(saves(&own).contains(&(2, Saved::Nothing)), "{own:?}");
        assert_eq!(own.last(), Some(&Answer::Done));
        let own = say(
            "test/learn/1",
            None,
            &[block(0, 0), block(1, 0), Ask::End],
            0,
        );
        assert_eq!(saves(&own).last(), Some(&(0, level(0.25))));
        let since = Instant::now();
        let asks = [block(0, 0), Ask::Save(6), Ask::End];
        let own = say("test/heavy/60000", None, &asks, 0);
        assert!(since.elapsed() < LAST * 3);
        let [(6, Saved::Failed(why))] = &saves(&own)[..] else {
            panic!("{own:?}")
        };
        assert!(why.contains("in time"));
        assert_eq!(own.last(), Some(&Answer::Done));
    }
    #[test]
    fn a_state_that_is_given_back_is_in_the_first_block() {
        let quarter = 0.25f64.to_le_bytes();
        let own = say("test/learn/9", Some(&quarter), &[block(0, 0), Ask::End], 0);
        assert!(matches!(&own[1], Answer::Audio(b) if b.audio == [[0.25; 2]; BLOCK]));
        // One that cannot take it does not play as if nothing were wrong.
        let own = say("test/half", Some(&quarter), &[block(0, 0)], 0);
        assert!(matches!(&own[..], [Answer::Refused(_)]), "{own:?}");
        // One that has changed as it was opened keeps that to itself until it plays.
        assert_eq!(say("test/large/8", None, &[], 200).len(), 1);
        let own = say("test/large/8", None, &[block(0, 0)], 200);
        assert_eq!(saves(&own).len(), 1);
    }
    #[test]
    fn a_large_state_lets_audio_pass() {
        let size = 40 * PART;
        let mut asks = vec![block(0, 0), Ask::Save(1)];
        asks.extend((1..100).map(|n| block(n, 0)));
        asks.push(Ask::End);
        let own = say(&format!("test/large/{size}"), None, &asks, 0);
        let first = own.iter().position(|a| matches!(a, Answer::Saved(1, _)));
        let blocks = |all: &[Answer]| {
            let audio = |a: &&Answer| matches!(a, Answer::Audio(_));
            all.iter().filter(audio).count()
        };
        assert_eq!(blocks(&own), 100);
        // Forty parts take a while, and some blocks overtook them, on a busy computer too.
        assert!(blocks(&own[..first.unwrap()]) > 4, "{first:?}");
    }
    #[test]
    fn one_that_cannot_go_on_says_why() {
        let own = say(
            "test/fail/1",
            None,
            &[block(0, 0), block(1, 0), block(2, 0)],
            0,
        );
        assert!(matches!(&own[1], Answer::Audio(_)));
        assert_eq!(own[2..], [Answer::Refused("it has had enough".into())]);
    }
    #[test]
    fn what_a_plug_in_does_by_itself_is_told() {
        let own = say(
            "test/moves/1",
            None,
            &[block(0, 0), block(1, 0), Ask::End],
            0,
        );
        let told = |a: &Answer| own.contains(a);
        assert!(told(&Answer::Moved(units::LEVEL, 0.125, 0)));
        assert!(told(&Answer::Tail(4800)));
        let Some(Answer::Knobs(knobs)) = own.iter().find(|a| matches!(a, Answer::Knobs(_))) else {
            panic!("{own:?}")
        };
        assert_eq!((knobs[0].most, knobs[0].now), (0.5, 0.125));
        assert_eq!(saves(&own).last(), Some(&(0, level(0.125))));
    }
}
