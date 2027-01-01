//! Every command that can have a key of the user's own, with its standard key. What is pressed
//! goes by here first, in every window: an own key becomes the standard one of its command, and
//! a standard key that was given away does nothing. Keys that a window has for itself are
//! neither given nor taken, so what is translated never means something else there. So all that looks at keys behind this goes
//! by this one table, and without own keys nothing is touched.
use super::*;
use edits::Command;
use egui::{Event, Key, Modifiers};
use gain_commands::Gain;
use riding::to::{Shot, Which};
use special::Special;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::LazyLock,
};

/// A key with what is held.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct Chord {
    /// Alt, Shift, Start and Control, which are Option, Shift, Control and Command on a Mac.
    held: [bool; 4],
    key: Key,
}
/// With Shift some keyboards name a key by its other sign.
const SIGNS: [(Key, Key); 7] = [
    (Key::Questionmark, Key::Slash),
    (Key::Colon, Key::Semicolon),
    (Key::Pipe, Key::Backslash),
    (Key::OpenCurlyBracket, Key::OpenBracket),
    (Key::CloseCurlyBracket, Key::CloseBracket),
    (Key::Exclamationmark, Key::Num1),
    (Key::Plus, Key::Equals),
];
impl Chord {
    pub fn new(held: Modifiers, key: Key) -> Self {
        let held = [held.alt, held.shift, start::is_held(held), held.command];
        let sign = SIGNS.iter().find(|s| held[1] && s.0 == key);
        Self {
            held,
            key: sign.map_or(key, |s| s.1),
        }
    }
    /// What is held, as an event has it.
    fn modifiers(self) -> Modifiers {
        let [alt, shift, start, command] = self.held;
        let mac = cfg!(target_os = "macos");
        Modifiers {
            alt,
            shift,
            ctrl: start || command && !mac,
            mac_cmd: command && (start || mac),
            command,
        }
    }
    /// As files have it, on every system.
    fn plain(self) -> String {
        self.written(["Alt", "Shift", "Win", "Ctrl"])
    }
    fn written(self, names: [&str; 4]) -> String {
        let mut out = String::new();
        for n in [3, 0, 2, 1] {
            if self.held[n] {
                out += names[n];
                out += "+";
            }
        }
        out + match self.key {
            Key::ArrowUp => "Up",
            Key::ArrowDown => "Down",
            Key::ArrowLeft => "Left",
            Key::ArrowRight => "Right",
            key => key.symbol_or_name(),
        }
    }
    /// As this system calls its keys.
    pub fn shown(self) -> String {
        self.written(match cfg!(target_os = "macos") {
            true => ["Option", "Shift", "Control", "Command"],
            false => ["Alt", "Shift", "Win", "Ctrl"],
        })
    }
    fn read(text: &str) -> Option<Self> {
        let mut held = [false; 4];
        let mut rest = text.trim();
        // The last sign can be a Plus itself.
        while let Some((one, more)) = rest.split_once('+').filter(|(_, m)| !m.is_empty()) {
            let n = ["Alt", "Shift", "Win", "Ctrl"]
                .iter()
                .position(|n| *n == one)?;
            held[n] = true;
            rest = more;
        }
        let key = Key::from_name(rest)?;
        Some(Self { held, key })
    }
    /// Whose own key it is, in any window. Then only its standard command has it, and keeps it.
    fn owner(self) -> Option<&'static str> {
        let [alt, _, start, command] = self.held;
        let clip = matches!(self.key, Key::C | Key::X | Key::V);
        if command && !start && clip {
            return Some("Cut, Copy and Paste");
        }
        if is_arrow(self.key) {
            return Some("notes and lists");
        }
        if !(alt || start || command) && self.key < Key::F1 {
            return Some("single keys and typing");
        }
        self.local().or_else(|| named(LOCAL, self))
    }
    /// What windows ask for that do not mind some of what is held, just as they ask.
    fn local(self) -> Option<&'static str> {
        let [alt, shift, start, command] = self.held;
        let (all, alone) = (command && !start, alt && !command && !start);
        let digit = (Key::Num0..=Key::Num8).contains(&self.key) || self.key == Key::Period;
        Some(match self.key {
            Key::OpenBracket | Key::CloseBracket if all => "the MIDI Editor",
            Key::S if all && (alt || shift) => "the MIDI Editor and the windows of plug-ins",
            Key::Z if command && (alt || start) => "Undo in other windows",
            Key::G | Key::N if all && !shift => "the MIDI Event List",
            Key::M | Key::F if all && !shift && !alt => "the MIDI Event List",
            Key::Equals if alone => "the MIDI Event List",
            _ if alone && digit => "Step Input",
            _ => return None,
        })
    }
    /// The same for whatever a command cannot be given.
    fn holder(self) -> Option<&'static str> {
        use Key::{Backspace, Delete, End, Enter, Escape, Home, Insert, PageDown, PageUp};
        let bare = self.held == [false; 4];
        match self.key {
            _ if self.owner().is_some() => self.owner(),
            Key::Plus | Key::Minus => Some("Nudge"),
            Key::Space | Enter => Some("playing and going to the start"),
            Escape | Key::Tab | Delete | Backspace | Insert | Home | End | PageUp | PageDown => {
                Some("fields, lists and windows")
            }
            key if bare && (Key::F5..=Key::F10).contains(&key) => Some("the tools"),
            key if key >= Key::F20 => Some("the keypad"),
            _ => named(HELD, self),
        }
    }
}

/// Where the keys of the keypad are, which have commands of their own.
fn is_of_keypad(place: Option<Key>) -> bool {
    place.is_some_and(|k| (Key::F20..=Key::F32).contains(&k))
}
type Held = &'static [(&'static str, &'static [&'static str])];
fn named(list: Held, chord: Chord) -> Option<&'static str> {
    let has = |keys: &[&str]| keys.iter().any(|k| Chord::read(k) == Some(chord));
    list.iter().find(|l| has(l.1)).map(|l| l.0)
}
/// What windows do with these on their own, which is not what the session does with them.
const LOCAL: Held = &[
    (
        "the Workspace",
        &[
            "Alt+I",
            "Alt+O",
            "Alt+J",
            "Alt+Shift+J",
            "Ctrl+Shift+F",
            "Ctrl+P",
            "Ctrl+D",
        ],
    ),
    ("Batch Rename", &["Ctrl+R", "Ctrl+T"]),
];
/// What is done with these where a command has them as well, or none yet.
const HELD: Held = &[
    (
        "fields",
        &[
            "Ctrl+A",
            "Ctrl+Alt+A",
            "Ctrl+Shift+A",
            "Ctrl+Alt+Shift+A",
            "Ctrl+Z",
            "Ctrl+Shift+Z",
            "Ctrl+Y",
            "Ctrl+H",
            "Ctrl+K",
            "Ctrl+U",
            "Ctrl+W",
            "Win+A",
            "Win+B",
            "Win+E",
            "Win+F",
            "Win+H",
            "Win+K",
            "Win+N",
            "Win+P",
            "Win+U",
            "Win+W",
        ],
    ),
    ("the Keyboard Focus", &["Alt+E", "Win+Y", "Win+I"]),
    ("crossfades", &["Alt+X"]),
    ("separating clips", &["Alt+B", "Alt+Shift+B"]),
];
/// What looks at these does not mind more Alt or Shift, in the order in which it looks.
const LOOSE: &[&str] = &[
    "Ctrl+=",
    "Ctrl+Shift+.",
    "Ctrl+.",
    "Ctrl+Alt+Space",
    "Ctrl+Shift+J",
    "Ctrl+J",
    "Alt+Space",
    "Ctrl+9",
    "Alt+K",
    "Ctrl+Shift+T",
    "Ctrl+Up",
    "Ctrl+Down",
    "Shift+R",
    "Shift+I",
    "Ctrl+Shift+I",
    "Ctrl+I",
    "Ctrl+Shift+N",
    "Ctrl+Alt+F",
    "Ctrl+2",
    "Alt+7",
    "Alt+;",
    "Alt+=",
    "Ctrl+Alt+M",
    "Ctrl+N",
    "Ctrl+A",
    "Ctrl+O",
    "Ctrl+Q",
    "F12",
    "Ctrl+Space",
    "Ctrl+Alt+B",
    "Ctrl+M",
    "Ctrl+B",
    "Ctrl+E",
    "Ctrl+Enter",
    "Ctrl+7",
    "Ctrl+C",
    "Ctrl+X",
    "Ctrl+V",
    "Ctrl+D",
    "Ctrl+Shift+Z",
    "Ctrl+Z",
    "Ctrl+Shift+S",
    "Ctrl+S",
];
/// Heard while something is typed as well, and in every window.
const ALWAYS: &[&str] = &[
    "Record",
    "Record, second key",
    "Pause",
    "Cancel Recording",
    "All MIDI Notes Off",
    "Wait for Note",
    "Online",
    "Online, second key",
    "Online Record",
];
fn is_arrow(key: Key) -> bool {
    use Key::{ArrowDown, ArrowLeft, ArrowRight, ArrowUp};
    matches!(key, ArrowDown | ArrowLeft | ArrowRight | ArrowUp)
}
/// The command that a press would reach with the standard keys: one with just this, or else
/// the first that does not mind what more is held.
fn reached(chord: Chord) -> Option<usize> {
    let row = |chord| ALL.iter().position(|r| r.chord == Some(chord));
    let [alt, shift, start, command] = chord.held;
    let minds = |own: &Chord| {
        let [less, lower, _, all] = own.held;
        own.key != chord.key || start || all != command || less && !alt || lower && !shift
    };
    let loose = || {
        let mut all = LOOSE.iter().filter_map(|k| Chord::read(k));
        all.find(|own| !minds(own)).and_then(row)
    };
    row(chord).or_else(loose)
}

type Run = fn(&mut Studio);
/// One command, by its place in the program and its name.
pub(super) struct Row {
    pub place: &'static str,
    pub name: &'static str,
    /// Its standard key, if it has one.
    pub chord: Option<Chord>,
    /// Does it, where no key of its own does.
    pub(super) run: Option<Run>,
}
impl Row {
    fn id(&self) -> String {
        format!("{}/{}", self.place, self.name)
    }
    /// Who else has its key and makes it stay.
    fn fixed(&self) -> Option<&'static str> {
        self.chord?.owner()
    }
}
/// Name, and the standard key as files have it.
type Names = &'static [(&'static str, &'static str)];
const TABLE: &[(&str, Names)] = &[
    (
        "File",
        &[
            ("New Session", "Ctrl+N"),
            ("Open Session", "Ctrl+O"),
            ("Save", "Ctrl+S"),
            ("Save As", "Ctrl+Shift+S"),
            ("Save As, second key", "Ctrl+Win+S"),
            ("Bounce Mix", "Ctrl+Alt+B"),
            ("Import Audio", "Ctrl+Shift+I"),
            ("Import Session Data", "Alt+Shift+I"),
            ("Import Video", "Ctrl+Alt+Shift+I"),
            ("Print Score", "Ctrl+P"),
            ("Exit", "Ctrl+Q"),
        ],
    ),
    (
        "Edit",
        &[
            ("Undo", "Ctrl+Z"),
            ("Undo, second key", "Win+Z"),
            ("Redo", "Ctrl+Shift+Z"),
            ("Redo, second key", "Win+Shift+Z"),
            ("Restore Last Selection", "Ctrl+Alt+Z"),
            ("Cut", "Ctrl+X"),
            ("Copy", "Ctrl+C"),
            ("Paste", "Ctrl+V"),
            ("Cut, second key", "Win+X"),
            ("Copy, second key", "Win+C"),
            ("Paste, second key", "Win+V"),
            ("Clear", "Ctrl+B"),
            ("Cut All Automation", "Alt+Shift+X"),
            ("Cut with All Automation", "Ctrl+Win+X"),
            ("Copy with All Automation", "Ctrl+Win+C"),
            ("Clear with All Automation", "Ctrl+Win+B"),
            ("Paste to Current Automation Type", "Ctrl+Win+V"),
            ("Duplicate with All Automation", "Ctrl+Win+D"),
            ("Write to Current", "Ctrl+/"),
            ("Write to All Enabled", "Ctrl+Alt+/"),
            ("Glide to Current", "Alt+/"),
            ("Glide to All Enabled", "Alt+Shift+/"),
            ("Insert Silence", "Ctrl+Win+Shift+E"),
            ("Duplicate", "Ctrl+D"),
            ("Repeat", "Alt+R"),
            ("Separate Clip at Selection", "Ctrl+E"),
            ("Separate Clip at Selection, second key", "Win+B"),
            ("Heal Separation", "Ctrl+H"),
            ("Consolidate Clip", "Alt+Shift+3"),
            ("Mute Clips", "Ctrl+M"),
            ("Strip Silence", "Ctrl+U"),
            ("TCE Edit to Timeline Selection", "Alt+Shift+U"),
            ("Copy Selection to Main Playlist", "Alt+Shift+Up"),
            ("Copy Selection to Target Playlist", "Alt+Win+V"),
            ("Trim Clip Start to Insertion", "Alt+Shift+7"),
            ("Trim Clip End to Insertion", "Alt+Shift+8"),
            ("Trim Clip to File Start", "Ctrl+Win+R"),
            ("Trim Clip to File End", "Ctrl+Win+Y"),
            ("Trim Clip to File Boundaries", "Ctrl+Win+T"),
            ("Trim Clip Start to Cursor", "Win+A"),
            ("Trim Clip End to Cursor", "Win+S"),
            ("Fade to Start", "Win+D"),
            ("Fade to End", "Win+G"),
            ("Crossfade at Cursor", "Win+F"),
            ("Crossfade", "Ctrl+Win+F"),
            ("Nudge Earlier", "Win+,"),
            ("Nudge Later", "Win+."),
            ("Nudge Earlier by the Next Value", "Win+M"),
            ("Nudge Later by the Next Value", "Win+/"),
            ("Snap to Next", "Alt+Win+."),
            ("Snap to Previous", "Alt+Win+,"),
            ("Snap Clip Start to Cursor", "Win+H"),
            ("Snap Sync Point to Cursor", "Win+J"),
            ("Snap Clip End to Cursor", "Win+K"),
        ],
    ),
    (
        "Selection",
        &[
            ("Select All", "Ctrl+A"),
            ("Play Edit", "Alt+["),
            ("Play Timeline", "Alt+]"),
            ("Play Edit, second key", "Win+["),
            ("Play Timeline, second key", "Win+]"),
            ("Change Timeline to Match Edit", "Alt+Shift+5"),
            ("Change Edit to Match Timeline", "Alt+Shift+6"),
            ("Change Timeline to Match Edit, second key", "Win+O"),
            ("Change Edit to Match Timeline, second key", "Win+0"),
            ("Edit Start to Timeline Start", "Alt+Win+Shift+0"),
            ("Edit End to Timeline End", "Ctrl+Win+Shift+0"),
            ("Timeline Start to Edit Start", "Alt+Win+Shift+O"),
            ("Timeline End to Edit End", "Ctrl+Win+Shift+O"),
            ("Link Timeline and Edit Selection", "Shift+/"),
            ("Double Selection", "Ctrl+Alt+Win+Shift+'"),
            ("Halve Selection", "Ctrl+Alt+Win+Shift+L"),
            ("Duplicate and Extend Selection", "Ctrl+Alt+Win+Shift+D"),
            ("Move Edit Left", "Ctrl+Alt+Win+L"),
            ("Move Edit Right", "Ctrl+Alt+Win+'"),
            ("Move Edit Up by Track Type", "Ctrl+Alt+Win+P"),
            ("Move Edit Down by Track Type", "Ctrl+Alt+Win+;"),
            ("Extend Edit Up by Track Type", "Ctrl+Alt+Win+Shift+P"),
            ("Extend Edit Down by Track Type", "Ctrl+Alt+Win+Shift+;"),
            ("Move Edit Up", "Win+P"),
            ("Move Edit Down", "Win+;"),
            ("Extend Edit Up", "Win+Shift+P"),
            ("Extend Edit Down", "Win+Shift+;"),
            ("Remove Edit From Top", "Alt+Win+P"),
            ("Remove Edit From Bottom", "Alt+Win+;"),
            ("Go to Next Edit", "Win+'"),
            ("Go to Previous Edit", "Win+L"),
            ("Select Next Clip", "Ctrl+Win+'"),
            ("Select Previous Clip", "Ctrl+Win+L"),
            ("Extend to Next Clip", "Ctrl+Win+Shift+'"),
            ("Extend to Previous Clip", "Ctrl+Win+Shift+L"),
            ("Extend to Song Start", "Win+Shift+Enter"),
        ],
    ),
    (
        "Clip",
        &[
            ("Edit Lock/Unlock", "Ctrl+L"),
            ("Time Lock/Unlock", "Alt+Win+L"),
            ("Group", "Ctrl+Alt+G"),
            ("Ungroup", "Ctrl+Alt+U"),
            ("Regroup", "Ctrl+Alt+R"),
            ("Loop", "Ctrl+Alt+L"),
            ("Rename", "Ctrl+Shift+R"),
            ("Batch Rename Clips", "Win+Shift+R"),
            ("Quantize to Grid", "Ctrl+0"),
            ("Clear Clip Gain", "Win+Shift+B"),
            ("Cut Clip Gain", "Win+Shift+X"),
            ("Copy Clip Gain", "Win+Shift+C"),
            ("Clip Gain Line", "Win+Shift+-"),
            ("Clip Gain Info", "Win+Shift+="),
            ("Add Clip Gain Point", "Win+Shift+E"),
            ("Clip Gain Up", "Win+Shift+Up"),
            ("Clip Gain Down", "Win+Shift+Down"),
            ("Clip Gain Earlier", "Win+Shift+M"),
            ("Clip Gain Earlier, second key", "Win+Shift+,"),
            ("Clip Gain Later", "Win+Shift+."),
            ("Clip Gain Later, second key", "Win+Shift+/"),
        ],
    ),
    (
        "Event",
        &[
            ("Quantize", "Alt+0"),
            ("Quantize Now", "Ctrl+Alt+0"),
            ("Change Duration", "Alt+P"),
            ("Transpose", "Alt+T"),
            ("Select/Split Notes", "Alt+Y"),
            ("Beat Detective", "Ctrl+8"),
            ("Identify Beat", "Ctrl+I"),
        ],
    ),
    (
        "Track",
        &[
            ("New", "Ctrl+Shift+N"),
            ("New Folder", "Ctrl+Alt+Shift+N"),
            ("Group Tracks", "Ctrl+G"),
            ("Duplicate Tracks", "Alt+Shift+D"),
            ("Batch Rename", "Alt+Shift+R"),
            ("Open/Close Folder", "Shift+F"),
            ("Mute Sends A-J", "Shift+Q"),
            ("Mute Sends A-E", "Shift+4"),
            ("Mute Sends F-J", "Shift+5"),
            ("Clear All Clip Indicators", "Alt+C"),
            ("Scroll To Track", "Ctrl+Alt+F"),
            ("Commit", "Alt+Shift+C"),
            ("Bounce", "Ctrl+Alt+Shift+B"),
            ("Record Enable", "Shift+R"),
            ("Input Monitor", "Shift+I"),
            ("Set All to Input Only", "Alt+K"),
            ("Move Record Enable Up", "Ctrl+Up"),
            ("Move Record Enable Down", "Ctrl+Down"),
            ("Next Playlist", "Shift+Down"),
            ("Previous Playlist", "Shift+Up"),
            ("New Playlist", "Win+\\"),
            ("New Playlist on Every Track", "Alt+Win+\\"),
            ("New Playlist on Selected Tracks", "Alt+Win+Shift+\\"),
            ("Duplicate Playlist", "Ctrl+Win+\\"),
            ("Duplicate Playlist on Every Track", "Ctrl+Alt+Win+\\"),
            (
                "Duplicate Playlist on Selected Tracks",
                "Ctrl+Alt+Win+Shift+\\",
            ),
        ],
    ),
    (
        "Transport",
        &[
            ("Record", "F12"),
            ("Record, second key", "Ctrl+Space"),
            ("Pause", "Win+Space"),
            ("Cancel Recording", "Ctrl+."),
            ("All MIDI Notes Off", "Ctrl+Shift+."),
            ("Wait for Note", "F11"),
            ("Online", "Ctrl+J"),
            ("Video Track Online", "Ctrl+Shift+J"),
            ("Online, second key", "Alt+Space"),
            ("Online Record", "Ctrl+Alt+Space"),
            ("Go to End", "Ctrl+Enter"),
            ("Go to Song Start", "Win+Enter"),
            ("TrackPunch", "Ctrl+Shift+T"),
            ("Dynamic Transport", "Ctrl+Win+P"),
            ("Pre/Post-Roll", "Ctrl+K"),
            ("Pre/Post-Roll from the Insertion", "Ctrl+Alt+Win+K"),
            ("Insertion Follows Playback", "Win+N"),
            ("Tab to Transients", TABS),
        ],
    ),
    (
        "View",
        &[
            ("Ruler Lines", "Ctrl+Alt+Win+R"),
            ("Folder Lines", "Ctrl+Alt+Win+F"),
            ("Zoom In", "Ctrl+]"),
            ("Zoom Out", "Ctrl+["),
            ("Zoom In, second key", "Win+T"),
            ("Zoom Out, second key", "Win+R"),
            ("Show Selection Start", "Win+Q"),
            ("Show Selection End", "Win+W"),
            ("Higher MIDI Notes", "Ctrl+Shift+]"),
            ("Lower MIDI Notes", "Ctrl+Shift+["),
            ("Zoom to Show All Notes", "Ctrl+Win+Shift+["),
            ("Higher Waveforms", "Ctrl+Alt+]"),
            ("Lower Waveforms", "Ctrl+Alt+["),
            ("Zoom Back", "Ctrl+Alt+E"),
            ("Show Whole Session", "Alt+A"),
            ("Show Whole Session, Same Height", "Ctrl+Win+["),
            ("Show Whole Session, Same Height, second key", "Alt+Win+A"),
            ("Usual Waveform Height", "Ctrl+Alt+Win+["),
            ("Zoom to Selection", "Alt+F"),
            ("Zoom to Selection, second key", "Ctrl+Win+]"),
            ("Zoom to Selection, third key", "Alt+Win+F"),
            ("Zoom Toggle", "Win+E"),
            ("Zoom Toggle, second key", "Alt+Win+E"),
            ("Keep Zoom Toggle", "Alt+Shift+E"),
            ("Zoom Preset 1", "Win+1"),
            ("Zoom Preset 2", "Win+2"),
            ("Zoom Preset 3", "Win+3"),
            ("Zoom Preset 4", "Win+4"),
            ("Zoom Preset 5", "Win+5"),
            ("Clip Effects Preset 1", "Ctrl+Win+1"),
            ("Clip Effects Preset 2", "Ctrl+Win+2"),
            ("Clip Effects Preset 3", "Ctrl+Win+3"),
            ("Clip Effects Preset 4", "Ctrl+Win+4"),
            ("Clip Effects Preset 5", "Ctrl+Win+5"),
            ("Higher Tracks", "Win+Up"),
            ("Lower Tracks", "Win+Down"),
            ("Fit All Shown Tracks", "Ctrl+Alt+Win+Up"),
            ("Fit All Shown Tracks, second key", "Ctrl+Alt+Win+Down"),
            ("Next Track View", "Ctrl+Win+Right"),
            ("Previous Track View", "Ctrl+Win+Left"),
            ("Next Track View on All Tracks", "Ctrl+Alt+Win+Right"),
            ("Previous Track View on All Tracks", "Ctrl+Alt+Win+Left"),
            ("Last Track View", "Win+-"),
            ("Last Track View on All Tracks", "Alt+Win+-"),
            ("Narrow Mix", "Ctrl+Alt+M"),
            ("Universe", "Alt+7"),
        ],
    ),
    (
        "Window",
        &[
            ("Mix and Edit", "Ctrl+="),
            ("MIDI Editor", "Win+="),
            ("Score Editor", "Alt+Win+="),
            ("MIDI Event List", "Alt+="),
            ("Workspace", "Alt+;"),
            ("Video", "Ctrl+9"),
            ("Hide All Floating Windows", "Ctrl+Alt+Win+W"),
            ("Session Setup", "Ctrl+2"),
        ],
    ),
    (
        "Tools",
        &[
            ("Shuffle Mode", "F1"),
            ("Slip Mode", "F2"),
            ("Spot Mode", "F3"),
            ("Grid Mode", "F4"),
            ("Smart Tool", "Ctrl+7"),
            ("Keyboard Focus on Commands", "Ctrl+Alt+1"),
            ("Keyboard Focus on the Clip List", "Ctrl+Alt+2"),
            ("Keyboard Focus on Groups", "Ctrl+Alt+3"),
        ],
    ),
];
const TABS: &str = match cfg!(target_os = "macos") {
    true => "Ctrl+Alt+Tab",
    false => "Ctrl+Alt+T",
};
/// Elsewhere Tab to Transients has it.
const THIN: &str = match cfg!(target_os = "macos") {
    true => "Ctrl+Alt+T",
    false => "",
};
/// Commands of the menus that no key of the list has. The one that has is done here as well.
const RUNS: &[(&str, &str, &str, Run)] = &[
    (
        "Setup",
        "Keyboard Shortcuts",
        "Win+Shift+K",
        Studio::open_keys,
    ),
    ("Setup", "Preferences", "", Studio::open_preferences),
    (
        "Window",
        "Session Search",
        "Win+Shift+S",
        Studio::open_search,
    ),
    ("Window", "Transport", "", |s| {
        s.floats.transport = s.turned(s.floats.transport);
    }),
    ("Window", "Big Counter", "", |s| {
        s.floats.counter = s.turned(s.floats.counter);
    }),
    ("Window", "Automation", "", |s| {
        s.floats.automation = s.turned(s.floats.automation);
    }),
    ("Window", "Undo History", "", |s| {
        s.floats.undo = s.turned(s.floats.undo);
    }),
    ("Window", "System Usage", "", |s| {
        s.usage.open = s.turned(s.usage.open);
    }),
    ("Window", "Color Palette", "", |s| {
        s.palette.open = s.turned(s.palette.open);
    }),
    ("Window", "Memory Locations", "", Studio::turn_memory),
    ("Window", "New Memory Location", "", Studio::new_location),
    (
        "Window",
        "Window Configuration List",
        "Ctrl+Alt+J",
        Studio::turn_configurations,
    ),
    ("Edit", "Copy to Send", "", |s| {
        s.within(Studio::ask_copy_send)
    }),
    ("Edit", "Space Clips", "", |s| s.within(Studio::ask_space)),
    ("Edit", "Shift", "", |s| s.within(Studio::ask_shift)),
    ("Edit", "Repeat to Fill Selection", "", |s| {
        s.does(Command::Special(Special::Paste { fill: true }));
    }),
    ("Edit", "Merge Markers", "", |s| {
        s.does(Command::Special(Special::Markers))
    }),
    ("Edit", "Merge MIDI", "", |s| {
        s.does(Command::Special(Special::Merge));
    }),
    ("Edit", "Trim to Current", "", |s| {
        s.within(|s| s.snapshot(Shot::Trim, Which::Current))
    }),
    ("Edit", "Trim to All Enabled", "", |s| {
        s.within(|s| s.snapshot(Shot::Trim, Which::Enabled))
    }),
    ("Edit", "Thin", THIN, |s| {
        s.within(|s| s.snapshot(Shot::Thin, Which::Current));
    }),
    ("Edit", "Glide Pan Only", "", |s| {
        s.within(|s| s.snapshot(Shot::Glide, Which::Pans));
    }),
    ("Edit", "Thin All", "", |s| {
        s.does(Command::Special(Special::Thin));
    }),
    ("Edit", "On Grid", "", |s| s.within(Studio::ask_grid)),
    ("Edit", "At Transients", "", |s| {
        s.within(Studio::ask_transients);
    }),
    ("Clip", "Send to Back", "", |s| {
        s.does(Command::Front(false))
    }),
    ("Clip", "Bring to Front", "", |s| {
        s.does(Command::Front(true))
    }),
    ("Clip", "Ungroup All", "", |s| {
        s.does(Command::Ungroup { all: true });
    }),
    ("Clip", "Unloop", "", |s| s.within(Studio::ask_unloop)),
    ("Clip", "Identify Sync Point", "", |s| s.does(Command::Sync)),
    ("Clip", "Remove Sync Point", "", |s| s.does(Command::Unsync)),
    ("Clip", "Elastic Properties", "", |s| {
        s.within(Studio::ask_elastic);
    }),
    ("Clip", "Nudge Contents Earlier", "", |s| {
        s.does(Command::Slip(s.nudge_value(), true));
    }),
    ("Clip", "Nudge Contents Later", "", |s| {
        s.does(Command::Slip(s.nudge_value(), false));
    }),
    ("Clip", "Bypass/Unbypass Clip Gain", "", |s| {
        s.does(Command::Gain(Gain::Bypass));
    }),
    ("Clip", "Render Clip Gain", "", |s| {
        s.does(Command::Gain(Gain::Render));
    }),
];
/// All commands. Their places in here are only good while the program runs.
pub(super) static ALL: LazyLock<Vec<Row>> = LazyLock::new(|| {
    let rows = TABLE.iter().flat_map(|(place, keys)| {
        keys.iter().map(|(name, key)| Row {
            place,
            name,
            chord: Chord::read(key),
            run: None,
        })
    });
    let runs = RUNS.iter().map(|&(place, name, key, run)| Row {
        place,
        name,
        chord: Chord::read(key),
        run: Some(run),
    });
    rows.chain(runs).collect()
});

/// The keys that the user has given to commands in place of the standard ones, or none.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Own {
    keys: BTreeMap<usize, Option<Chord>>,
    tags: BTreeMap<usize, String>,
    /// What another Bro Tools has written and this one does not know.
    others: BTreeMap<String, String>,
}
impl Own {
    pub fn is_own(&self, n: usize) -> bool {
        self.keys.contains_key(&n)
    }
    /// The key of a command as it is now.
    pub fn of(&self, n: usize) -> Option<Chord> {
        self.keys.get(&n).copied().unwrap_or(ALL[n].chord)
    }
    pub fn give(&mut self, n: usize, chord: Option<Chord>) {
        match chord == ALL[n].chord {
            true => _ = self.keys.remove(&n),
            false => _ = self.keys.insert(n, chord),
        }
    }
    pub fn reset(&mut self, n: usize) {
        self.keys.remove(&n);
    }
    /// The other commands that the key of this one reaches, or whose key reaches this one.
    pub fn clashes(&self, n: usize) -> Vec<usize> {
        let Some(own) = self.of(n) else {
            return vec![];
        };
        let takes = |a: usize| self.of(a).filter(|_| self.is_own(a)).and_then(reached);
        let taken = takes(n).filter(|m| !self.is_own(*m));
        let all = (0..ALL.len()).filter(|&m| {
            let loose = taken == Some(m) || !self.is_own(n) && takes(m) == Some(n);
            m != n && (self.of(m) == Some(own) || loose)
        });
        all.collect()
    }
    /// What becomes of a press. `busy` is while something is typed or asked, which hears only
    /// a few commands.
    fn fate(&self, chord: Chord, busy: bool) -> Fate {
        let heard = |n: &usize| !busy || ALWAYS.contains(&ALL[*n].name);
        let given = self.keys.iter().find(|(_, c)| **c == Some(chord));
        let given = given.map(|(n, _)| *n);
        let standard = reached(chord);
        if let Some(n) = given.filter(heard) {
            return Fate::For(n);
        }
        match standard.filter(heard) {
            // It was taken from there, or belongs to another now.
            Some(n) if given.is_some() || self.is_own(n) => Fate::Nothing,
            Some(n) if ALL[n].run.is_some() => Fate::For(n),
            _ => Fate::Same,
        }
    }
    /// As files have it, command by command. One list, as the preferences replace a list whole.
    pub fn write(&self) -> serde_json::Value {
        let key = |c: &Option<Chord>| c.map(Chord::plain).unwrap_or_default();
        let own = self.keys.iter().map(|(n, c)| (ALL[*n].id(), key(c)));
        let others = self.others.clone().into_iter();
        let tags = self
            .tags
            .iter()
            .map(|(n, tag)| (format!("@tag/{}", ALL[*n].id()), tag.clone()));
        let pairs = own.chain(tags).chain(others).collect::<Vec<_>>();
        serde_json::json!(pairs)
    }
    /// Returns how many keys cannot be had here as well.
    pub fn read(saved: serde_json::Value) -> Result<(Self, usize)> {
        let saved = serde_json::from_value::<Vec<(String, String)>>(saved);
        let (mut out, mut left) = (Self::default(), 0);
        let mut seen = BTreeSet::new();
        for (id, key) in saved.map_err(|_| "this is no list of keys")? {
            if !seen.insert(id.clone()) {
                return Err(format!("{id} is in the list twice").into());
            }
            if let Some(command) = id.strip_prefix("@tag/")
                && let Some(n) = ALL.iter().position(|r| r.id() == command)
            {
                if key.chars().count() > 128 || key.chars().any(char::is_control) {
                    return Err("invalid shortcut tag".into());
                }
                out.tags.insert(n, key);
                continue;
            }
            let Some(n) = ALL.iter().position(|r| r.id() == id) else {
                out.others.insert(id, key);
                continue;
            };
            let chord = Chord::read(&key);
            let can = key.is_empty() || chord.is_some_and(|c| c.holder().is_none());
            match chord == ALL[n].chord || can && ALL[n].fixed().is_none() {
                true => out.give(n, chord),
                false => left += 1,
            }
        }
        Ok((out, left))
    }
}
/// What one press does, for as long as it is held and as it is let go.
#[derive(Clone, Copy, PartialEq)]
enum Fate {
    Same,
    Nothing,
    For(usize),
}

/// What the windows have of it, and what was asked for in them.
#[derive(Clone, Default)]
struct Shared {
    own: Arc<Own>,
    /// The window whose next key is for the list, whatever it does otherwise.
    listens: Option<egui::ViewportId>,
    /// What the main window does next, and whether that was asked for before this frame.
    runs: Vec<(usize, bool)>,
    /// What was pressed for that.
    caught: Option<(Chord, bool)>,
    /// Keys that are down, by their places.
    down: Vec<(egui::ViewportId, Key, Fate)>,
}
fn shared<T>(ctx: &egui::Context, with: impl FnOnce(&mut Shared) -> T) -> T {
    ctx.data_mut(|d| with(d.get_temp_mut_or_default(egui::Id::new("own keys"))))
}
pub(super) fn publish(ctx: &egui::Context, own: &Arc<Own>) {
    shared(ctx, |s| {
        if !Arc::ptr_eq(&s.own, own) {
            s.own = own.clone();
        }
    });
}
/// What a menu shows beside a command: this, or the user's own key for it.
pub(super) fn shown(ctx: &egui::Context, name: &str, keys: &str) -> String {
    let own = shared(ctx, |s| s.own.clone());
    if own.keys.is_empty() {
        return keys.to_owned();
    }
    let chord = Chord::read(keys);
    let by_key = chord.and_then(|c| ALL.iter().position(|r| r.chord == Some(c)));
    let name = name.trim_end_matches('…');
    let by_name = || ALL.iter().position(|r| r.chord.is_none() && r.name == name);
    match by_key.or_else(by_name).filter(|n| own.is_own(*n)) {
        Some(n) => own.of(n).map(Chord::shown).unwrap_or_default(),
        None => keys.to_owned(),
    }
}
/// An item of a menu with its key.
pub(super) fn button<'a>(ui: &egui::Ui, name: &'a str, keys: &str) -> egui::Button<'a> {
    egui::Button::new(name).shortcut_text(shown(ui.ctx(), name, keys))
}
/// The same for a standard key that the menu writes in another way.
pub(super) fn shown_as(ctx: &egui::Context, keys: &str, written: String) -> String {
    match shown(ctx, "", keys) {
        same if same == keys => written,
        own => own,
    }
}
/// What menus call the Start key.
pub(super) fn start_name() -> &'static str {
    match cfg!(target_os = "macos") {
        true => "Ctrl",
        false => "Win",
    }
}
/// Makes the keys that a window is told of those of the commands they are for.
pub(super) fn translate(ctx: &egui::Context, window: egui::ViewportId, events: &mut Vec<Event>) {
    let busy = ctx.wants_keyboard_input() || ctx.memory(|m| m.top_modal_layer().is_some());
    let root = window == egui::ViewportId::ROOT;
    let mut runs = vec![];
    shared(ctx, |s| {
        let listens = s.listens == Some(window);
        let mut clipped = Modifiers::COMMAND;
        // What a press writes goes with it.
        let mut mute = listens;
        events.retain_mut(|event| {
            if let Some(held) = start::clipped(event) {
                clipped = held;
                return false;
            }
            let (key, physical_key, pressed, modifiers) = match event {
                Event::WindowFocused(_) => {
                    s.down.retain(|d| d.0 != window);
                    return true;
                }
                Event::Text(_) => return !mute,
                Event::Copy | Event::Cut | Event::Paste(_) if listens => {
                    let key = match event {
                        Event::Copy => Key::C,
                        Event::Cut => Key::X,
                        _ => Key::V,
                    };
                    s.caught.get_or_insert((Chord::new(clipped, key), false));
                    return false;
                }
                Event::Key {
                    key,
                    physical_key,
                    pressed,
                    modifiers,
                    ..
                } => (key, physical_key, pressed, modifiers),
                _ => return true,
            };
            // Without a place a key and its other sign are one.
            let sign = SIGNS.iter().find(|s| s.0 == *key).map_or(*key, |s| s.1);
            let place = physical_key.unwrap_or(sign);
            let at = s.down.iter().position(|d| (d.0, d.1) == (window, place));
            let fate = match at {
                Some(at) if *pressed => s.down[at].2,
                Some(at) => s.down.swap_remove(at).2,
                None if !*pressed => return true,
                None => {
                    let chord = Chord::new(*modifiers, *key);
                    let pad =
                        is_of_keypad(*physical_key) || keypad::is_sign(*physical_key, *modifiers);
                    let fate = if listens {
                        s.caught.get_or_insert((chord, pad));
                        Fate::Nothing
                    } else if pad {
                        Fate::Same
                    } else {
                        s.own.fate(chord, busy)
                    };
                    if let Fate::For(n) = fate
                        && ALL[n].run.is_some()
                    {
                        runs.push((n, root));
                    }
                    s.down.push((window, place, fate));
                    fate
                }
            };
            mute = *pressed && fate != Fate::Same;
            let row = match fate {
                Fate::Same => return true,
                Fate::Nothing => return false,
                Fate::For(n) => &ALL[n],
            };
            let Some(chord) = row.chord.filter(|_| row.run.is_none()) else {
                return false;
            };
            (*key, *physical_key) = (chord.key, Some(chord.key));
            *modifiers = chord.modifiers();
            true
        });
        if root {
            // Nobody took it in time, as with any key behind a dialog.
            s.runs.retain(|r| !r.1);
            s.runs.iter_mut().for_each(|r| r.1 = true);
        }
        s.runs.extend(&runs);
    });
    if !root && !runs.is_empty() {
        ctx.request_repaint_of(egui::ViewportId::ROOT);
    }
}

#[path = "key_lists.rs"]
mod lists;
/// The window with all of them.
#[derive(Default)]
pub(super) struct Keys {
    open: bool,
    search: String,
    /// The place that is shown alone.
    place: Option<&'static str>,
    only_own: bool,
    lists: lists::Options,
    only_clashes: bool,
    by_key: bool,
    /// The key that is searched for.
    sought: Option<Chord>,
    picked: Option<usize>,
    /// The command that gets the next key.
    gets: Option<usize>,
    told: String,
}
const NAME: &str = "Keyboard Shortcuts";
const SIZE: egui::Vec2 = vec2(860., 520.);
const COLUMNS: [(f32, &str); 4] = [
    (62., "Place"),
    (290., "Command"),
    (160., "Key"),
    (120., "Conflict"),
];
fn cell<T>(ui: &mut egui::Ui, wide: f32, add: impl FnOnce(&mut egui::Ui) -> T) -> T {
    let left = egui::Layout::left_to_right(egui::Align::Center);
    let own = ui.allocate_ui_with_layout(vec2(wide, 18.), left, |ui| {
        ui.set_min_width(wide);
        add(ui)
    });
    own.inner
}

impl Studio {
    fn does(&mut self, command: Command) {
        if self.doc.is_some() {
            self.action(command.into());
        }
    }
    fn within(&mut self, ask: Run) {
        if self.doc.is_some() {
            ask(self);
        }
    }
    pub(super) fn open_keys(&mut self) {
        self.keys.open = self.turned(self.keys.open);
        if self.keys.open {
            self.find_key_presets();
        }
    }
    /// Does what was asked for by a key that only this table knows.
    pub(super) fn run_keys(&mut self, ctx: &egui::Context) -> bool {
        let runs = shared(ctx, |s| std::mem::take(&mut s.runs));
        let any = !runs.is_empty();
        for run in runs.into_iter().filter_map(|r| ALL[r.0].run) {
            run(self);
        }
        any
    }
    fn change_key(&mut self, change: impl FnOnce(&mut Own)) {
        let mut own = (*self.preferences.keys).clone();
        change(&mut own);
        self.keep_keys(own);
    }
    pub(super) fn keys_window(&mut self, ctx: &egui::Context) -> Option<Action> {
        if !self.keys.open {
            (self.keys.gets, self.keys.by_key, self.keys.sought) = (None, false, None);
            shared(ctx, |s| (s.listens, s.caught) = (None, None));
            return None;
        }
        let shell = window::Shell {
            id: egui::Id::new(NAME),
            title: NAME,
            size: SIZE,
            least: vec2(860., 260.),
        };
        let mut window = None;
        let (open, key) = window::show(ctx, &shell, |ui| {
            window = Some(ui.ctx().viewport_id());
            self.keys_face(ui);
        });
        self.keys.open = open;
        let listens = self.keys.gets.is_some() || self.keys.by_key;
        shared(ctx, |s| s.listens = window.filter(|_| open && listens));
        key
    }
    fn keys_face(&mut self, ui: &mut egui::Ui) {
        if let Some((chord, pad)) = shared(ui.ctx(), |s| s.caught.take()) {
            self.take_key(chord, pad);
        }
        egui::Frame::NONE.inner_margin(8).show(ui, |ui| {
            self.keys_head(ui);
            self.key_options(ui);
            ui.separator();
            let low = 26.;
            let room = (ui.available_height() - low).max(60.);
            ui.allocate_ui(vec2(ui.available_width(), room), |ui| self.keys_list(ui));
            ui.horizontal(|ui| self.keys_foot(ui));
        });
    }
    fn take_key(&mut self, chord: Chord, pad: bool) {
        let Some(n) = self.keys.gets else {
            self.keys.sought = Some(chord).filter(|c| c.key != Key::Escape);
            return;
        };
        self.keys.gets = None;
        self.keys.told.clear();
        if chord.key == Key::Escape {
            return;
        }
        let holder = if pad {
            Some("the keypad")
        } else {
            chord.holder()
        };
        if let Some(holder) = holder.filter(|_| ALL[n].chord != Some(chord)) {
            self.keys.told = format!("{} stays with {holder}", chord.shown());
            return;
        }
        self.change_key(|own| own.give(n, Some(chord)));
        let others = self.preferences.keys.clashes(n);
        if let Some(other) = others.first() {
            self.keys.told = format!("{} has this key as well", self.command_label(&ALL[*other]));
        }
    }
    fn keys_head(&mut self, ui: &mut egui::Ui) {
        let keys = &mut self.keys;
        ui.horizontal(|ui| {
            let hint = match keys.sought {
                Some(chord) => chord.shown(),
                None if keys.by_key => "Press a key".into(),
                None => "Search".into(),
            };
            let edit = egui::TextEdit::singleline(&mut keys.search)
                .hint_text(hint)
                .desired_width(200.);
            ui.add_enabled(!keys.by_key, edit);
            let press = ui.toggle_value(&mut keys.by_key, "Search by Key");
            if press.changed() {
                (keys.sought, keys.gets) = (None, None);
                keys.search.clear();
            }
            let all = keys.place.unwrap_or("All places");
            egui::ComboBox::from_id_salt("key places")
                .selected_text(all)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut keys.place, None, "All places");
                    let places = TABLE.iter().map(|t| t.0);
                    for place in places.chain(["Setup"]) {
                        ui.selectable_value(&mut keys.place, Some(place), place);
                    }
                });
            ui.toggle_value(&mut keys.only_own, "Custom");
            ui.toggle_value(&mut keys.only_clashes, "Conflicts");
        });
    }
    /// Keep the stored command identifiers stable when the two key sets swap.
    fn command_label(&self, row: &Row) -> String {
        if self.preferences.usual.effects_keys {
            if let Some(n) = row.name.strip_prefix("Zoom Preset ") {
                return format!("Clip Effects Preset {n}");
            }
            if let Some(n) = row.name.strip_prefix("Clip Effects Preset ") {
                return format!("Zoom Preset {n}");
            }
        }
        row.name.to_owned()
    }
    /// The commands that the search and the filters leave.
    fn keys_found(&self) -> Vec<usize> {
        let (keys, own) = (&self.keys, &self.preferences.keys);
        let words = keys.search.to_lowercase();
        let words = words.split_whitespace().collect::<Vec<_>>();
        let fits = |n: &usize| {
            let (row, chord) = (&ALL[*n], own.of(*n));
            let text =
                format!("{} {} {}", row.place, self.command_label(row), own.tag(*n)).to_lowercase();
            let key = chord.map(Chord::shown).unwrap_or_default().to_lowercase();
            words.iter().all(|w| text.contains(w) || key == *w)
                && keys.place.is_none_or(|p| p == row.place)
                && (!keys.only_own || own.is_own(*n))
                && (!keys.only_clashes || !own.clashes(*n).is_empty())
                && keys.sought.is_none_or(|s| {
                    // A key alone finds all that have it.
                    let bare = s.held == [false; 4];
                    chord.is_some_and(|c| c == s || bare && c.key == s.key)
                })
        };
        let mut found = (0..ALL.len()).filter(fits).collect::<Vec<_>>();
        self.keys.lists.order(self, &mut found);
        found
    }
    fn keys_list(&mut self, ui: &mut egui::Ui) {
        let found = self.keys_found();
        let (mut gets, mut change) = (None, None::<Box<dyn FnOnce(&mut Own)>>);
        let high = 20.;
        let rows = egui::ScrollArea::vertical().auto_shrink(false);
        ui.horizontal(|ui| {
            for (wide, name) in COLUMNS {
                cell(ui, wide, |ui| ui.label(RichText::new(name).weak()));
            }
        });
        rows.show_rows(ui, high, found.len(), |ui, seen| {
            for &n in &found[seen] {
                let (row, own) = (&ALL[n], &self.preferences.keys);
                let (chord, is_own) = (own.of(n), own.is_own(n));
                let others = own.clashes(n);
                ui.horizontal(|ui| {
                    let [place, command, key, clash] = COLUMNS.map(|c| c.0);
                    cell(ui, place, |ui| ui.label(RichText::new(row.place).weak()));
                    let on = self.keys.picked == Some(n);
                    let label = match own.tag(n) {
                        "" => self.command_label(row),
                        tag => format!("{}  ·  {tag}", self.command_label(row)),
                    };
                    let name = egui::Button::selectable(on, label).truncate();
                    let name = cell(ui, command, |ui| ui.add(name));
                    if name.clicked() {
                        self.keys.picked = Some(n);
                        self.keys.lists.tag = own.tag(n).to_owned();
                    }
                    let waits = self.keys.gets == Some(n);
                    let text = match (waits, chord.map(Chord::shown)) {
                        (true, _) => RichText::new("Press a key").color(ACCENT),
                        (_, Some(text)) => RichText::new(text),
                        (_, None) => RichText::new("none").weak(),
                    };
                    let button = egui::Button::new(text).min_size(vec2(key, 0.));
                    let free = row.fixed().is_none();
                    let press = cell(ui, key, |ui| ui.add_enabled(free, button));
                    let press = press.on_hover_text("Click, and press the new key");
                    if let Some(holder) = row.fixed() {
                        press.on_disabled_hover_text(format!(
                            "It stays, as it is also a key of {holder}"
                        ));
                        return;
                    }
                    if press.clicked() || name.double_clicked() {
                        gets = Some(n);
                    }
                    let other = others
                        .first()
                        .map(|o| self.command_label(&ALL[*o]))
                        .unwrap_or_default();
                    let other = RichText::new(other).color(C::LIGHT_RED);
                    cell(ui, clash, |ui| ui.add(egui::Label::new(other).truncate()));
                    if !others.is_empty() && ui.button("Resolve").clicked() {
                        change = Some(Box::new(move |own: &mut Own| {
                            let free = others.into_iter().filter(|o| ALL[*o].fixed().is_none());
                            free.for_each(|o| own.give(o, None));
                        }));
                    }
                    if chord.is_some() && ui.button("Clear").clicked() {
                        change = Some(Box::new(move |own: &mut Own| own.give(n, None)));
                    }
                    if is_own && ui.button("Reset").clicked() {
                        change = Some(Box::new(move |own: &mut Own| own.reset(n)));
                    }
                });
            }
        });
        if let Some(n) = gets {
            self.keys.lists.tag = self.preferences.keys.tag(n).to_owned();
            self.keys.told.clear();
            (self.keys.picked, self.keys.gets, self.keys.by_key) = (Some(n), Some(n), false);
        }
        if let Some(change) = change {
            self.keys.told.clear();
            self.change_key(change);
        }
    }
    fn keys_foot(&mut self, ui: &mut egui::Ui) {
        let any = *self.preferences.keys != Own::default();
        if ui
            .add_enabled(
                !self.preferences.keys.keys.is_empty(),
                egui::Button::new("Reset All"),
            )
            .clicked()
        {
            self.keys.told.clear();
            self.change_key(|own| own.keys.clear());
        }
        let file = || FileDialog::new().add_filter("Keys of Bro Tools", &["json"]);
        if ui.button("Import…").clicked()
            && let Some(path) = file().pick_file()
        {
            self.keys.told = match self.import_keys(&path) {
                Ok(told) => told,
                Err(e) => format!("Error · {e}"),
            };
        }
        if ui.add_enabled(any, egui::Button::new("Export…")).clicked()
            && let Some(mut path) = file().set_file_name("Keys.json").save_file()
        {
            if path.extension().is_none() {
                path.set_extension("json");
            }
            self.keys.told = match surfaces::keep(&path, &self.preferences.keys.write()) {
                Ok(()) => format!("Exported to {}", path.display()),
                Err(e) => format!("Error · {e}"),
            };
        }
        ui.label(&self.keys.told);
    }
    fn import_keys(&mut self, path: &Path) -> Result<String> {
        // No list of keys is longer.
        if std::fs::metadata(path)?.len() > 1 << 20 {
            return Err("this is no list of keys".into());
        }
        let (own, left) = Own::read(serde_json::from_slice(&std::fs::read(path)?)?)?;
        let left = left + own.others.len();
        self.keys.picked = None;
        self.keys.lists.tag.clear();
        self.keys.gets = None;
        self.keep_keys(own);
        Ok(match left {
            0 => "Imported".into(),
            n => format!("Imported, but for {n} that cannot be had here"),
        })
    }
}

#[cfg(test)]
#[path = "key_table_tests.rs"]
mod tests;
