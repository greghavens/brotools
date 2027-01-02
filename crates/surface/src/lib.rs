//! Control surfaces of any brand, reached through Mackie Control, HUI, the
//! own protocols of the Command|8, Digi 002 and 003, plain MIDI messages, also over the
//! network, or OSC.
//!
//! The application sees tracks and buttons, never bytes. Call
//! [`Driver::poll`], apply the events to the session, then pass the resulting
//! [`State`] to [`Driver::show`], in that order. Applying first keeps a fader
//! from returning to a position the hand has already left. Run both on a
//! control thread or a thread of their own, never on an audio thread: they
//! allocate and talk to the operating system.
mod button;
#[cfg(target_os = "linux")]
pub mod capture_level;
#[cfg(target_os = "linux")]
pub mod clock_source;
mod codec;
mod command8;
mod console;
#[cfg(target_os = "linux")]
mod desk_link;
mod digi;
mod diginet;
mod driver;
mod generic;
mod hui;
mod identity;
mod inputs;
pub mod keys;
pub mod ltc;
mod mcu;
mod midi;
mod model;
mod motor;
pub mod motu;
mod osc;
mod profile;
mod surface;
mod tcp;
pub mod timecode;
mod udp;
#[cfg(target_os = "linux")]
mod usb;
mod wire;

pub use button::Button;
pub use driver::{Driver, Gate, Names, Pair, Port, Ports};
pub use generic::{Action, Control, Kind, Learn, Mode};
pub use midi::{Midi, MidiKeys, Speaks, speakers};
pub use model::{Bond, Counter, Event, Knob, On, Pot, State, StripKey, Target, Track, Wheel};
pub use osc::Map;
pub use profile::{Profile, Protocol, Status, built_in};
pub use surface::Surface;
pub use tcp::{Question, Tcp};
pub use udp::Udp;
