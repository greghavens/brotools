//! Plug-ins of others, each in a helper process of its own. Whatever happens in
//! there, the session and its recordings go on.
//!
//! The audio callback exchanges blocks with threads over rings and never waits.
//! The threads speak with the helper over pipes, see `wire`. No code of a
//! plug-in is loaded into Bro Tools itself.
pub mod clap;
mod drive;
mod far;
mod give;
pub mod helper;
mod keep;
pub mod link;
pub mod lv2;
pub mod notes;
mod plist;
mod plugs;
pub mod presets;
mod print;
pub mod scan;
mod settings;
pub mod table;
mod told;
mod turtle;
mod units;
mod window;
pub mod wire;
pub use keep::{Helper, Hosting, LEAD, State, Status};
pub use plugs::{Pinned, Plugs, Told};
pub use units::{Door, LEVEL, Unit};
pub use window::Event;
/// The left and the right sample.
pub type Frame = [f32; 2];
pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
