//! What keys are called. Middle C has no name that all makers agree on.
use std::cell::Cell;

/// The octave of middle C, which is key 60, or plain numbers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MiddleC {
    #[default]
    C3,
    C4,
    C5,
    Number,
}
thread_local! {
    // Names are for the window, which has one thread.
    static MIDDLE: Cell<MiddleC> = const { Cell::new(MiddleC::C3) };
}
/// What the names that this thread writes and reads go by from now on.
pub fn call_middle_c(as_: MiddleC) {
    MIDDLE.set(as_);
}
/// The octave that key 0 is in. None while keys go by their numbers.
pub fn lowest_octave() -> Option<i16> {
    match MIDDLE.get() {
        MiddleC::C3 => Some(-2),
        MiddleC::C4 => Some(-1),
        MiddleC::C5 => Some(0),
        MiddleC::Number => None,
    }
}
pub fn key_name(key: u8, flats: bool) -> String {
    const SHARP: [&str; 12] = [
        "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
    ];
    const FLAT: [&str; 12] = [
        "C", "Db", "D", "Eb", "E", "F", "Gb", "G", "Ab", "A", "Bb", "B",
    ];
    let names = if flats { FLAT } else { SHARP };
    match lowest_octave() {
        Some(first) => {
            let octave = i16::from(key / 12) + first;
            format!("{}{octave}", names[usize::from(key % 12)])
        }
        None => key.to_string(),
    }
}
