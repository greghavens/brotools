use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, time::Duration};

/// Chosen by the host. Commands carry it, so a bank move or a reordered session
/// cannot send a late fader move to another track.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct TrackId(pub u64);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Target {
    Track(TrackId),
    Master,
}

/// Buttons repeated on every strip.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Key {
    Select,
    Solo,
    Mute,
    Arm,
    Encoder,
}

/// Buttons found once on a surface.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Button {
    Play,
    Stop,
    Record,
    Rewind,
    Forward,
    Start,
    End,
    Loop,
    LoopRecord,
    Punch,
    Online,
    Audition,
    In,
    Out,
    PreRoll,
    PostRoll,
    Click,
    Marker,
    BankLeft,
    BankRight,
    ChannelLeft,
    ChannelRight,
    Shift,
    Option,
    Control,
    Command,
    Scrub,
    Shuttle,
    Up,
    Down,
    Left,
    Right,
    Zoom,
    Nudge,
    Flip,
    Group,
    SoloClear,
    Undo,
    Redo,
    Save,
    Enter,
    Cancel,
    Cut,
    Copy,
    Paste,
    Delete,
    Separate,
    Read,
    Write,
    Touch,
    Latch,
    Trim,
    AutoOff,
    Track,
    Pan,
    Send,
    Plugin,
    Eq,
    Dynamics,
    Instrument,
    MixWindow,
    EditWindow,
    TransportWindow,
    /// Lamps only.
    Timecode,
    Beats,
    AnySolo,
    Function(u8),
    Footswitch(u8),
    /// A button without a neutral name, by its number in that protocol.
    Other(u16),
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Light {
    #[default]
    Off,
    On,
    Flash,
}

impl From<bool> for Light {
    fn from(on: bool) -> Self {
        if on { Self::On } else { Self::Off }
    }
}

/// What a codec reads. Strips count from zero within one unit. The strip equal to
/// `Layout::strips` is the master fader.
#[derive(Clone, Debug, PartialEq)]
pub enum Input {
    Fader { strip: u8, value: f32 },
    Touch { strip: u8, on: bool },
    Encoder { strip: u8, delta: i32 },
    Knob { strip: u8, value: f32 },
    Key { strip: u8, key: Key, on: bool },
    /// A state from a mixer, not a press.
    Set { strip: u8, key: Key, on: bool },
    Button { button: Button, on: bool },
    Jog { delta: i32 },
    Online,
    Offline,
}

/// What a codec writes. Fader and ring positions run from 0 to 1.
#[derive(Clone, Debug, PartialEq)]
pub enum Output<'a> {
    Fader { strip: u8, value: f32 },
    Ring { strip: u8, value: Option<f32> },
    Key { strip: u8, key: Key, light: Light },
    Button { button: Button, light: Light },
    /// Row 0 is the name, row 1 the value.
    Text { strip: u8, row: u8, text: &'a str },
    /// Left and right peaks in dBFS.
    Meter { strip: u8, level: [f32; 2] },
    Timecode(&'a str),
    Message(&'a str),
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Layout {
    pub strips: u8,
    pub master: bool,
    /// Faders that move by themselves. Others use soft takeover.
    pub motor: bool,
    /// Fader touch is reported.
    pub touch: bool,
    /// Reported moves must be sent back while touched, or the fader springs back.
    pub follow: bool,
    /// Meters fall by themselves and need a steady signal repeated.
    pub decay: bool,
}

/// One protocol. Bytes are a MIDI stream, or one whole datagram.
pub trait Codec: Send {
    fn layout(&self) -> Layout;
    /// The port has just opened. Report `Input::Online` once output is accepted.
    fn connect(&mut self, now: Duration, input: &mut Vec<Input>, out: &mut Vec<Vec<u8>>);
    fn receive(
        &mut self,
        bytes: &[u8],
        now: Duration,
        input: &mut Vec<Input>,
        out: &mut Vec<Vec<u8>>,
    );
    fn send(&mut self, output: &Output, out: &mut Vec<Vec<u8>>);
    fn tick(&mut self, _now: Duration, _input: &mut Vec<Input>, _out: &mut Vec<Vec<u8>>) {}
    fn close(&mut self, _out: &mut Vec<Vec<u8>>) {}
}

/// What the host should do.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    /// Fader position from 0 to 1. See [`crate::taper`] for decibels.
    Fader {
        target: Target,
        value: f32,
    },
    /// Every touch is released, also after a bank move or a lost surface.
    Touch {
        target: Target,
        on: bool,
    },
    Encoder {
        track: TrackId,
        delta: i32,
    },
    /// Pan position from 0 to 1.
    Knob {
        track: TrackId,
        value: f32,
    },
    Key {
        track: TrackId,
        key: Key,
        on: bool,
        modifiers: Modifiers,
    },
    /// Make the state match. Other keys are presses for the host to interpret.
    Set {
        track: TrackId,
        key: Key,
        on: bool,
    },
    Button {
        button: Button,
        on: bool,
        modifiers: Modifiers,
    },
    Jog {
        delta: i32,
        modifiers: Modifiers,
    },
    /// The first track now on the surface.
    Bank {
        first: usize,
    },
    Connected {
        unit: usize,
    },
    Disconnected {
        unit: usize,
    },
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Modifiers {
    pub shift: bool,
    pub option: bool,
    pub control: bool,
    pub command: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TrackState {
    pub id: TrackId,
    pub name: String,
    /// Second display line, such as the level or pan.
    pub value: String,
    /// Fader position from 0 to 1.
    pub fader: f32,
    /// Pan from 0, left, to 1, right. None darkens the ring.
    pub pan: Option<f32>,
    pub selected: bool,
    pub solo: bool,
    pub mute: bool,
    pub armed: bool,
    /// Left and right peaks in dBFS.
    pub meter: [f32; 2],
}

impl TrackState {
    pub fn new(id: TrackId, name: impl Into<String>) -> Self {
        Self {
            id,
            name: name.into(),
            value: String::new(),
            fader: 0.,
            pan: Some(0.5),
            selected: false,
            solo: false,
            mute: false,
            armed: false,
            meter: [f32::NEG_INFINITY; 2],
        }
    }
}

/// Everything a surface shows. The host replaces it whole, and only changes are sent.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    /// Mixer order. Banks move over this list.
    pub tracks: Vec<TrackState>,
    pub master: f32,
    /// Transport and mode lamps. A missing button is dark.
    pub lights: BTreeMap<Button, Light>,
    /// Digits with `:`, `;`, `.` or space between fields.
    pub timecode: String,
    pub message: String,
}
