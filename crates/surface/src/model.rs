//! What a surface says and shows, whatever protocol it speaks.
use crate::Button;
use std::collections::BTreeSet;

/// What a control turns, as the application names it. It comes back with everything that
/// a hand does there, so nothing of that can reach another control.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct Bond(pub [u64; 4]);
/// What a fader or a knob of a strip is for.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum On {
    /// The volume or the pan of its track.
    #[default]
    Own,
    Bond(Bond),
    Nothing,
}
impl On {
    pub(crate) fn target(self, track: Option<u64>) -> Option<Target> {
        match self {
            Self::Own => track.map(Target::Track),
            Self::Bond(bond) => Some(Target::Bond(bond)),
            Self::Nothing => None,
        }
    }
}

/// A fader's owner. Tracks carry whatever stable number the application
/// gives them in [`Track::id`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Target {
    Track(u64),
    Bond(Bond),
    Master,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum StripKey {
    Mute,
    Solo,
    Arm,
    Select,
    /// The V-Pot was pressed, or V-Sel on a HUI.
    Pot,
    Auto,
    Insert,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Wheel {
    #[default]
    Jog,
    Scrub,
    Shuttle,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Event {
    /// A hand took hold of a fader or let go of it. Every hold ends, even
    /// when the unit is unplugged or the bank moves under the hand.
    Touch {
        on: Target,
        held: bool,
    },
    /// Fader travel from 0 at the bottom to 1 at the top. Use the taper of the
    /// on-screen fader so both agree.
    Fader {
        on: Target,
        position: f32,
    },
    /// Clicks of the V-Pot above a track, clockwise positive.
    Pan {
        track: u64,
        ticks: i32,
    },
    /// A pan knob with ends was turned. -1 is left and 1 is right.
    PanTo {
        track: u64,
        at: f32,
    },
    /// Clicks of a knob with a bond, where it was turned to if it has ends, from 0 to 1,
    /// and that it was pressed.
    Turn {
        on: Bond,
        ticks: i32,
    },
    TurnTo {
        on: Bond,
        at: f32,
    },
    Push {
        on: Bond,
    },
    /// A strip button went down.
    Strip {
        track: u64,
        key: StripKey,
    },
    /// A mixer changed a mute or solo of its own. Take over the state instead
    /// of switching to the other one.
    Set {
        track: u64,
        key: StripKey,
        on: bool,
    },
    /// Transport and every other button. Every press ends in a release.
    Button {
        button: Button,
        down: bool,
    },
    /// The first strip now shows this position in the track list.
    Bank {
        first: usize,
    },
    /// Clicks of the jog wheel, clockwise positive.
    Jog {
        wheel: Wheel,
        ticks: i32,
    },
    /// Clicks of a plug-in parameter knob without a bond. HUI has four, and a
    /// scroll knob numbered 4.
    Parameter {
        knob: u8,
        ticks: i32,
    },
    /// A unit answered or stopped answering.
    Link {
        unit: usize,
        up: bool,
    },
}

/// What the lights around a V-Pot show.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum Pot {
    #[default]
    Off,
    /// -1 is left and 1 is right.
    Pan(f32),
    /// 0 to 1, filling from the left.
    Level(f32),
    /// 0 to 1, opening from the center.
    Width(f32),
}

impl Pot {
    /// Where a knob with ends stands for it, from 0 to 1.
    pub(crate) fn place(self) -> Option<f32> {
        match self {
            Self::Pan(at) => Some((at + 1.) / 2.),
            Self::Level(at) => Some(at),
            Self::Off | Self::Width(_) => None,
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Track {
    /// Unique, and unchanged while the track exists.
    pub id: u64,
    pub name: String,
    /// Shown under the name on Mackie Control. HUI strips have one line.
    pub value: String,
    /// Fader travel from 0 to 1.
    pub fader: f32,
    pub fader_on: On,
    pub pot: Pot,
    pub pot_on: On,
    pub mute: bool,
    pub solo: bool,
    pub arm: bool,
    pub select: bool,
    /// Peak since the last call in dBFS, left and right.
    pub peak: [f32; 2],
    /// Overload light on Mackie Control. It stays until cleared here.
    pub clip: bool,
}
impl Default for Track {
    fn default() -> Self {
        Self {
            id: 0,
            name: String::new(),
            value: String::new(),
            fader: 0.,
            fader_on: On::Own,
            pot: Pot::Off,
            pot_on: On::Own,
            mute: false,
            solo: false,
            arm: false,
            select: false,
            peak: [f32::NEG_INFINITY; 2],
            clip: false,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum Counter {
    #[default]
    Blank,
    Timecode {
        hours: u8,
        minutes: u8,
        seconds: u8,
        frames: u8,
    },
    Bars {
        /// Bars ahead of the first can count down from zero.
        bar: i64,
        beat: u32,
        tick: u32,
    },
    Time {
        minutes: u32,
        seconds: u32,
        millis: u32,
    },
    Feet {
        feet: u32,
        frames: u32,
    },
    Samples(u64),
}
impl Counter {
    /// For displays that take any text.
    pub(crate) fn text(self) -> String {
        match self {
            Self::Blank => String::new(),
            Self::Timecode {
                hours,
                minutes,
                seconds,
                frames,
            } => format!("{hours:02}:{minutes:02}:{seconds:02}:{frames:02}"),
            Self::Bars { bar, beat, tick } => format!("{bar}|{beat}|{tick:03}"),
            Self::Time {
                minutes,
                seconds,
                millis,
            } => format!("{minutes}:{seconds:02}.{millis:03}"),
            Self::Feet { feet, frames } => format!("{feet}+{frames:02}"),
            Self::Samples(at) => at.to_string(),
        }
    }
    /// Characters from left to right, each with its decimal point. `wide` is
    /// the ten digits of a Mackie Control, otherwise the eight of a HUI.
    pub(crate) fn digits(self, wide: bool) -> Vec<(u8, bool)> {
        let size = if wide { 10 } else { 8 };
        // The low digits of a number, space padded unless zeros are asked for.
        let field = |n: u64, width: usize, zeros: usize| {
            let text = format!("{:>width$}", format!("{n:0zeros$}"));
            text[text.len() - width..].to_owned()
        };
        let n = u64::from;
        let text = match self {
            Self::Blank => String::new(),
            Self::Timecode {
                hours,
                minutes,
                seconds,
                frames,
            } => {
                let end = if wide { 3 } else { 2 };
                format!(
                    "{}.{}.{}.{}",
                    field(hours.into(), end, 2),
                    field(minutes.into(), 2, 2),
                    field(seconds.into(), 2, 2),
                    field(frames.into(), end, 2)
                )
            }
            Self::Bars { bar, beat, tick } => {
                // The wide display has a subdivision field we leave dark.
                let gap = if wide { "  " } else { "" };
                let bar = match bar {
                    0.. => field(bar.unsigned_abs(), 3, 1) + ".",
                    // A HUI has no minus. No number is better than a wrong one.
                    _ if !wide => "   ".into(),
                    -99.. => format!("{bar:>3}."),
                    // Without its first digits it would be another bar.
                    _ => "---.".into(),
                };
                let beat = field(n(beat), 2, 1);
                format!("{bar}{beat}.{gap}{}", field(n(tick), 3, 3))
            }
            Self::Time {
                minutes,
                seconds,
                millis,
            } => format!(
                "{}.{}.{}",
                field(n(minutes), size - 5, 1),
                field(n(seconds), 2, 2),
                field(n(millis), 3, 3)
            ),
            Self::Feet { feet, frames } => {
                format!("{}.{}", field(n(feet), size - 2, 1), field(n(frames), 2, 2))
            }
            Self::Samples(at) => field(at, size, 1),
        };
        let mut digits: Vec<(u8, bool)> = vec![];
        for c in text.bytes() {
            match digits.last_mut() {
                Some(last) if c == b'.' => last.1 = true,
                _ => digits.push((c, false)),
            }
        }
        digits.resize(size, (b' ', false));
        digits
    }
}

/// A knob that belongs to no track.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Knob {
    /// Both are shown in place of those of the track below.
    pub name: String,
    pub value: String,
    pub pot: Pot,
    /// The same as travel of a fader, from 0 to 1.
    pub fader: f32,
    pub on: On,
}
/// Everything the units can show. Give all tracks in mixer order: the surface
/// picks the ones in view.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct State {
    pub tracks: Vec<Track>,
    /// What the knobs turn from the left on, over all units, if that is nothing of the
    /// tracks. Knobs without an entry do nothing then.
    pub knobs: Option<Vec<Knob>>,
    /// The faders have those, and the knobs are for the tracks.
    pub flip: bool,
    /// Lights around the four parameter knobs of a HUI, and what they turn.
    pub parameters: [(Pot, On); 4],
    /// Travel of the master fader, from 0 to 1.
    pub master: f32,
    /// Buttons that are lit. A remapped button lights with its new function.
    pub lights: BTreeSet<Button>,
    pub counter: Counter,
    /// Short name of what the V-Pots control.
    pub assignment: String,
    /// The two lines of forty characters on a HUI.
    pub message: [String; 2],
}

/// Printable ASCII, padded or cut to `width`.
pub(crate) fn fit(text: &str, width: usize) -> Vec<u8> {
    let ascii = |c| {
        if (' '..='~').contains(&c) {
            c as u8
        } else {
            b'?'
        }
    };
    let mut out: Vec<u8> = text.chars().take(width).map(ascii).collect();
    out.resize(width, b' ');
    out
}
/// A name that has to go in fewer characters. Drops spaces, then small vowels
/// from the end, and only then the tail. A number at the end stays, as it may
/// be all that tells two tracks apart.
pub(crate) fn shorten(name: &str, width: usize) -> Vec<u8> {
    let name = name.trim();
    if name.chars().count() <= width {
        return fit(name, width);
    }
    let word = name.trim_end_matches(|c: char| c.is_ascii_digit());
    let number = &name[word.len()..];
    let (word, number) = if number.len() < width {
        (word, number)
    } else {
        (name, "")
    };
    let room = width - number.len();
    let mut c: Vec<char> = word.chars().filter(|c| *c != ' ').collect();
    while c.len() > room {
        let Some(at) = c.iter().rposition(|c| "aeiou".contains(*c)) else {
            break;
        };
        c.remove(at);
    }
    c.truncate(room);
    fit(
        &c.into_iter().chain(number.chars()).collect::<String>(),
        width,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    fn text(counter: Counter, wide: bool) -> String {
        let point = |d| if d { "." } else { "" };
        let digits = counter.digits(wide);
        assert_eq!(digits.len(), if wide { 10 } else { 8 });
        let each = |(c, dot): &(u8, bool)| format!("{}{}", *c as char, point(*dot));
        digits.iter().map(each).collect()
    }
    #[test]
    fn counters_fill_their_fields() {
        let code = Counter::Timecode {
            hours: 1,
            minutes: 2,
            seconds: 3,
            frames: 4,
        };
        assert_eq!(text(code, true), " 01.02.03. 04");
        assert_eq!(text(code, false), "01.02.03.04");
        let bars = |bar| Counter::Bars {
            bar,
            beat: 3,
            tick: 48,
        };
        assert_eq!(text(bars(12), true), " 12. 3.  048");
        assert_eq!(text(bars(1234), false), "234. 3.048");
        assert_eq!(text(bars(0), true), "  0. 3.  048");
        assert_eq!(text(bars(-7), true), " -7. 3.  048");
        assert_eq!(text(bars(-99), true), "-99. 3.  048");
        assert_eq!(text(bars(-100), true), "---. 3.  048");
        assert_eq!(text(bars(i64::MIN), true), "---. 3.  048");
        assert_eq!(text(bars(-7), false), "    3.048");
        assert_eq!(bars(-999_999).text(), "-999999|3|048");
        let time = Counter::Time {
            minutes: 61,
            seconds: 5,
            millis: 7,
        };
        assert_eq!(text(time, true), "   61.05.007");
        assert_eq!(text(time, false), " 61.05.007");
        let feet = Counter::Feet {
            feet: 90,
            frames: 3,
        };
        assert_eq!(text(feet, false), "    90.03");
        assert_eq!(text(Counter::Samples(u64::MAX), true), "3709551615");
        assert_eq!(text(Counter::Samples(0), false), "       0");
        assert_eq!(text(Counter::Blank, true), "          ");
    }
    #[test]
    fn names_stay_readable_and_printable() {
        assert_eq!(shorten("Kick", 4), b"Kick");
        assert_eq!(shorten("Lead Vocal", 6), b"LedVcl");
        assert_eq!(shorten("Lead Vocal", 4), b"LdVc");
        assert_eq!(shorten("Audio 12", 6), b"Audi12");
        assert_eq!(shorten("Ü\u{7f}x", 4), b"??x ");
        assert_eq!(shorten("", 4), b"    ");
    }
}
