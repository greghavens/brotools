//! Control surfaces, independent of the interface and the audio callback.
//!
//! A [`Codec`] turns one protocol into neutral [`Input`] and [`Output`]. A
//! [`Surface`] joins units into one bank, protects faders under a hand, takes
//! over fixed faders softly, and repaints after a reconnect. [`spawn`] runs it on
//! its own thread. Nothing here may be called from an audio callback.
pub mod command8;
#[cfg(feature = "diginet")]
pub mod diginet;
pub mod generic;
pub mod hui;
pub mod mcu;
mod midi;
mod model;
pub mod osc;
mod runner;
mod surface;
pub mod taper;
pub mod transport;

pub use model::*;
pub use runner::{Handle, spawn};
pub use surface::{Status, Surface, Unit};

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
