//! Bounded MIDI byte stream reader and display helpers shared by the codecs.
use std::time::Duration;

const MAX_SYSEX: usize = 4096;

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum Msg<'a> {
    /// Channel message. The second data byte is zero when the message has one.
    Short(u8, u8, u8),
    /// Body without F0 and F7.
    SysEx(&'a [u8]),
    Reset,
}

/// Keeps partial and running-status messages between calls. Malformed bytes are
/// skipped up to the next status byte.
#[derive(Default)]
pub(crate) struct Parser {
    status: u8,
    data: [u8; 2],
    have: usize,
    sysex: Option<Vec<u8>>,
}

impl Parser {
    pub fn feed(&mut self, bytes: &[u8], mut f: impl FnMut(Msg)) {
        for &b in bytes {
            match b {
                0xff => {
                    *self = Self::default();
                    f(Msg::Reset);
                }
                0xf8..=0xfe => {}
                0xf0 => {
                    *self = Self::default();
                    self.sysex = Some(Vec::new());
                }
                0xf7 => {
                    if let Some(body) = self.sysex.take() {
                        f(Msg::SysEx(&body));
                    }
                    self.status = 0;
                }
                0x80.. => {
                    self.sysex = None;
                    self.have = 0;
                    self.status = if b < 0xf0 { b } else { 0 };
                }
                _ => {
                    if let Some(body) = &mut self.sysex {
                        body.push(b);
                        if body.len() > MAX_SYSEX {
                            self.sysex = None;
                        }
                    } else if self.status != 0 {
                        self.data[self.have] = b;
                        self.have += 1;
                        let need = 2 - usize::from(matches!(self.status & 0xf0, 0xc0 | 0xd0));
                        if self.have == need {
                            self.have = 0;
                            let second = if need == 2 { self.data[1] } else { 0 };
                            f(Msg::Short(self.status, self.data[0], second));
                        }
                    }
                }
            }
        }
    }
}

pub(crate) fn sysex(header: &[u8], body: impl IntoIterator<Item = u8>) -> Vec<u8> {
    let mut m = vec![0xf0];
    m.extend_from_slice(header);
    m.extend(body);
    m.push(0xf7);
    m
}

/// Exactly `width` printable ASCII bytes.
pub(crate) fn ascii(text: &str, width: usize) -> impl Iterator<Item = u8> + '_ {
    text.chars()
        .map(|c| if matches!(c, ' '..='~') { c as u8 } else { b'?' })
        .chain(std::iter::repeat(b' '))
        .take(width)
}

/// Rightmost digit first. The flag is a point after the digit.
pub(crate) fn digits(text: &str) -> Vec<(u8, bool)> {
    let mut out = Vec::new();
    let mut point = false;
    for c in text.bytes().rev() {
        if c.is_ascii_digit() {
            out.push((c - b'0', point));
            point = false;
        } else {
            point = true;
        }
    }
    out
}

/// Lit steps out of 12. Thresholds are the HUI meter scale.
pub(crate) fn steps(db: f32) -> u8 {
    const SCALE: [f32; 12] = [
        -60., -50., -40., -30., -20., -14., -10., -8., -6., -4., -2., 0.,
    ];
    SCALE.iter().filter(|&&t| db >= t).count() as u8
}

pub(crate) fn unit(value: f32) -> f32 {
    if value.is_nan() {
        0.
    } else {
        value.clamp(0., 1.)
    }
}

/// Send at once, then on every period.
#[derive(Default)]
pub(crate) struct Every(Option<Duration>);

impl Every {
    pub fn due(&mut self, now: Duration, period: Duration) -> bool {
        let due = self.0.is_none_or(|t| now >= t);
        if due {
            self.0 = Some(now + period);
        }
        due
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(parts: &[&[u8]]) -> Vec<String> {
        let mut p = Parser::default();
        let mut out = Vec::new();
        for part in parts {
            p.feed(part, |m| out.push(format!("{m:x?}")));
        }
        out
    }

    #[test]
    fn running_status_splits_and_interruptions() {
        assert_eq!(
            read(&[&[0xb0, 1], &[2, 3, 0xf8], &[4, 0xd0, 5]]),
            ["Short(b0, 1, 2)", "Short(b0, 3, 4)", "Short(d0, 5, 0)"]
        );
        // A status byte abandons an unfinished message and an open sysex.
        assert_eq!(
            read(&[&[1, 2, 0x90, 1, 0xf0, 7, 0x90, 1, 2, 0xf7, 3]]),
            ["Short(90, 1, 2)"]
        );
        assert_eq!(
            read(&[&[0xf0, 1], &[2, 0xf7, 5], &[0xff]]),
            ["SysEx([1, 2])", "Reset"]
        );
    }

    #[test]
    fn endless_sysex_is_dropped() {
        let mut p = Parser::default();
        p.feed(&[0xf0], |_| panic!());
        for _ in 0..20_000 {
            p.feed(&[1], |_| panic!());
        }
        assert!(p.sysex.is_none());
        p.feed(&[0xf7], |_| panic!());
    }

    #[test]
    fn digits_read_from_the_right() {
        assert_eq!(
            digits("1:23.4"),
            [(4, false), (3, true), (2, false), (1, true)]
        );
    }
}
