//! Offline control-change preview. Focusrite Pro MIDI Controller User
//! Guide 1.01, tables A and B, PRE emulation. No transport or device state.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Control {
    Source,
    Pad,
    Phantom,
    Phase,
    HighPass,
    Gain,
}

/// Channel and input are one-based. Switches use 0 or 1 in the UI.
/// Source and gain use their documented codes, without unit conversion.
pub(crate) fn message(channel: u8, input: u8, control: Control, value: u8) -> Option<[u8; 3]> {
    if !(1..=16).contains(&channel) || !(1..=8).contains(&input) {
        return None;
    }
    let (offset, data) = match control {
        Control::Source if value <= 2 => (0, value),
        Control::Pad if value <= 1 => (2, 127 * value),
        Control::Phantom if value <= 1 => (4, 127 * value),
        Control::Phase if value <= 1 => (5, 127 * value),
        Control::HighPass if value <= 1 => (6, 127 * value),
        Control::Gain if value <= 23 => (9, value),
        _ => return None,
    };
    Some([0xb0 | (channel - 1), 16 * (input - 1) + offset, data])
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preview_uses_one_based_channels_and_only_listed_values() {
        use Control::*;
        assert_eq!(message(1, 1, Source, 0), Some([0xb0, 0, 0]));
        assert_eq!(message(2, 2, Source, 1), Some([0xb1, 16, 1]));
        assert_eq!(message(3, 3, Source, 2), Some([0xb2, 32, 2]));
        assert_eq!(message(16, 8, Gain, 23), Some([0xbf, 121, 23]));
        assert_eq!(message(1, 1, Gain, 0), Some([0xb0, 9, 0]));
        for (control, cc) in [(Pad, 114), (Phantom, 116), (Phase, 117), (HighPass, 118)] {
            assert_eq!(message(9, 8, control, 0), Some([0xb8, cc, 0]));
            assert_eq!(message(9, 8, control, 1), Some([0xb8, cc, 127]));
            assert_eq!(message(9, 8, control, 2), None);
        }
        for (ch, input) in [(0, 1), (17, 1), (1, 0), (1, 9), (255, 255)] {
            assert_eq!(message(ch, input, Gain, 1), None);
        }
        assert_eq!(message(1, 1, Gain, 24), None);
        assert_eq!(message(1, 1, Source, 3), None);
    }
}
