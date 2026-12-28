//! Splits a MIDI byte stream into messages.

/// Longest system-exclusive message kept. Surfaces send far less.
const LONGEST: usize = 256;

#[derive(Debug, PartialEq)]
pub(crate) enum Message<'a> {
    /// Status and data. The second data byte is zero when the status has one.
    Short(u8, u8, u8),
    /// Everything between the F0 and the F7.
    Sysex(&'a [u8]),
    /// The sender has just been switched on.
    Reset,
    /// The rest of a message was lost, after its status and perhaps its first
    /// data byte. It may have been a release.
    Cut(u8, Option<u8>),
}

/// Follows running status, tolerates realtime bytes anywhere, and drops
/// anything truncated, oversized or out of place.
#[derive(Default)]
pub(crate) struct Parser {
    status: u8,
    /// The status has just been sent and has no data yet.
    bare: bool,
    first: Option<u8>,
    sysex: Option<Vec<u8>>,
}
impl Parser {
    /// Whether the rest of a message is still to come.
    pub fn within(&self) -> bool {
        self.bare || self.first.is_some() || self.sysex.is_some()
    }
    fn cut(&mut self, each: &mut impl FnMut(Message)) {
        let first = self.first.take();
        if std::mem::take(&mut self.bare) || first.is_some() {
            each(Message::Cut(self.status, first));
        }
    }
    pub fn feed(&mut self, byte: u8, each: &mut impl FnMut(Message)) {
        match byte {
            0xff => {
                *self = Self::default();
                each(Message::Reset);
            }
            // Clock and active sensing may interrupt any message.
            0xf8.. => {}
            0xf7 => {
                if let Some(body) = self.sysex.take().filter(|b| b.len() <= LONGEST) {
                    each(Message::Sysex(&body));
                }
                self.cut(each);
            }
            0x80.. => {
                self.cut(each);
                self.sysex = (byte == 0xf0).then(Vec::new);
                // System messages cancel running status.
                self.status = if byte < 0xf0 { byte } else { 0 };
                self.bare = byte < 0xf0;
            }
            _ => {
                self.bare = false;
                if let Some(body) = &mut self.sysex {
                    // One byte too many marks the message as unusable.
                    if body.len() <= LONGEST {
                        body.push(byte);
                    }
                } else if self.status & 0xe0 == 0xc0 {
                    each(Message::Short(self.status, byte, 0));
                } else if self.status != 0 {
                    match self.first.take() {
                        Some(first) => each(Message::Short(self.status, first, byte)),
                        None => self.first = Some(byte),
                    }
                }
            }
        }
    }
}

/// Splits complete messages carrying their own status bytes, as the codecs
/// write them. MIDI drivers accept one message at a time.
pub(crate) fn messages(bytes: &[u8]) -> impl Iterator<Item = &[u8]> {
    let mut rest = bytes;
    std::iter::from_fn(move || {
        let end = |b: &u8| *b >= 0x80 && *b != 0xf7;
        let stop = rest
            .iter()
            .skip(1)
            .position(end)
            .map_or(rest.len(), |n| n + 1);
        let (message, after) = rest.split_at(stop);
        rest = after;
        (!message.is_empty()).then_some(message)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn parse(bytes: &[u8]) -> Vec<String> {
        let (mut parser, mut out) = (Parser::default(), vec![]);
        for b in bytes {
            parser.feed(*b, &mut |m| out.push(format!("{m:x?}")));
        }
        out
    }
    #[test]
    fn running_status_survives_realtime_bytes() {
        assert_eq!(
            parse(&[0x90, 1, 0xf8, 0x7f, 2, 0xfe, 0, 0xd0, 0x13, 0x24]),
            [
                "Short(90, 1, 7f)",
                "Short(90, 2, 0)",
                "Short(d0, 13, 0)",
                "Short(d0, 24, 0)"
            ]
        );
    }
    #[test]
    fn damaged_messages_are_dropped_and_the_next_one_is_kept() {
        // Data without status, a truncated note, a stray end, a cut sysex.
        assert_eq!(
            parse(&[5, 6, 0x90, 1, 0xb0, 7, 8, 0xf7, 0xf0, 1, 2, 0x80, 3, 4]),
            ["Cut(90, Some(1))", "Short(b0, 7, 8)", "Short(80, 3, 4)"]
        );
        // System common ends running status, so its data is not a note.
        assert_eq!(parse(&[0x90, 1, 2, 0xf2, 3, 4, 5, 6]), ["Short(90, 1, 2)"]);
        // Clock between a status and its data is no interruption.
        assert_eq!(
            parse(&[0x80, 0xf8, 0x90, 0xf8, 1, 2, 0x90, 0xf0]),
            ["Cut(80, None)", "Short(90, 1, 2)", "Cut(90, None)"]
        );
        assert_eq!(parse(&[0xf0, 1, 0xf8, 2, 0xf7]), ["Sysex([1, 2])"]);
        assert_eq!(parse(&[0x90, 1, 0xff, 2]), ["Reset"]);
    }
    #[test]
    fn endless_sysex_is_bounded() {
        let mut bytes = vec![0xf0];
        bytes.extend([1; 100_000]);
        let mut parser = Parser::default();
        for b in &bytes {
            parser.feed(*b, &mut |_| panic!("incomplete"));
        }
        assert_eq!(parser.sysex.as_ref().unwrap().len(), LONGEST + 1);
        parser.feed(0xf7, &mut |_| panic!("oversized"));
        parser.feed(0x90, &mut |_| panic!());
        parser.feed(1, &mut |_| panic!());
        let mut seen = false;
        parser.feed(2, &mut |m| seen = m == Message::Short(0x90, 1, 2));
        assert!(seen);
    }
    #[test]
    fn output_splits_at_every_status() {
        let bytes = [0xb0, 0x0c, 1, 0xb0, 0x2c, 0x41, 0xf0, 9, 0xf7, 0xd0, 3];
        let split: Vec<_> = messages(&bytes).collect();
        assert_eq!(
            split,
            [
                &[0xb0, 0x0c, 1][..],
                &[0xb0, 0x2c, 0x41],
                &[0xf0, 9, 0xf7],
                &[0xd0, 3]
            ]
        );
        assert_eq!(messages(&[]).count(), 0);
    }
}
