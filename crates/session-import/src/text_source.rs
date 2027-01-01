//! A file can appear in the clip list or on the event itself. Offsets count
//! samples from the start of that file. Timestamps are never trim positions.
use super::{label, text_time::Scale};
use brotools_engine::Result;
use serde::Serialize;

pub(super) struct Row<'a> {
    pub line: usize,
    pub columns: &'a [String],
    pub fields: &'a [&'a str],
}

impl<'a> Row<'a> {
    pub fn column(&self, aliases: &[&str]) -> Result<Option<&'a str>> {
        let number = self.line;
        let mut matches = self
            .columns
            .iter()
            .enumerate()
            .filter(|(_, h)| aliases.contains(&h.as_str()));
        let Some((index, _)) = matches.next() else {
            return Ok(None);
        };
        if matches.next().is_some() {
            return Err(format!("line {number}: ambiguous {}", aliases[0]).into());
        }
        Ok(Some(*self.fields.get(index).ok_or_else(|| {
            format!("line {number}: missing {}", aliases[0])
        })?))
    }

    pub fn source(&self) -> Result<Source> {
        let at = self.line;
        let file = match self.column(&["FILE NAME", "SOURCE FILE"])? {
            Some("") => return Err(format!("line {at}: missing source file").into()),
            Some(path) => path.to_owned(),
            None => String::new(),
        };
        let offset = self
            .column(&["SOURCE OFFSET", "SOURCE OFFSET (SAMPLES)"])?
            .map(|v| {
                v.parse::<u64>()
                    .map_err(|_| format!("line {at}: expected a source offset in samples"))
            })
            .transpose()?;
        let channel = match self
            .column(&["SOURCE CHANNEL", "FILE CHANNEL"])?
            .map(label)
            .as_deref()
        {
            Some("1") => Some(Channel::First),
            Some("LEFT" | "L") => Some(Channel::Left),
            Some("RIGHT" | "R" | "2") => Some(Channel::Right),
            Some("INTERLEAVED" | "STEREO") => Some(Channel::Stereo),
            None => None,
            _ => {
                return Err(format!("line {at}: need a one-based source channel or stereo").into());
            }
        };
        let numbered = match self.column(&["CHANNEL"])? {
            Some("1") => true,
            Some("") | None => false,
            _ => {
                return Err(format!(
                    "line {at}: multiple track channels require an interleaved print"
                )
                .into());
            }
        };
        Ok(Source {
            file,
            offset,
            channel,
            numbered,
            implicit_units: self.columns.iter().any(|v| v == "SOURCE OFFSET"),
        })
    }
}

#[derive(Clone, Copy, PartialEq, Serialize)]
enum Channel {
    First,
    Left,
    Right,
    Stereo,
}

#[derive(Clone, PartialEq, Serialize)]
pub(super) struct Source {
    #[serde(rename = "source")]
    pub file: String,
    pub offset: Option<u64>,
    #[serde(rename = "source_channel")]
    channel: Option<Channel>,
    #[serde(skip)]
    numbered: bool,
    #[serde(skip)]
    implicit_units: bool,
}

impl Source {
    pub fn resolve(
        &mut self,
        clip: &str,
        listed: Option<&Self>,
        scale: Scale,
        line: usize,
    ) -> Result<()> {
        if let Some(listed) = listed {
            if !self.file.is_empty() && self.file != listed.file {
                return Err(format!("line {line}: conflicting sources for {clip}").into());
            }
            self.file.clone_from(&listed.file);
            if self.offset.zip(listed.offset).is_some_and(|(a, b)| a != b) {
                return Err(format!("line {line}: conflicting source offsets for {clip}").into());
            }
            self.offset = self.offset.or(listed.offset);
            self.channel = match (self.channel, listed.channel) {
                (Some(Channel::First), Some(Channel::Left))
                | (Some(Channel::Left), Some(Channel::First)) => Some(Channel::Left),
                (Some(a), Some(b)) if a != b => {
                    return Err(
                        format!("line {line}: conflicting source channels for {clip}").into(),
                    );
                }
                (event, listed) => event.or(listed),
            };
            self.numbered |= listed.numbered;
            self.implicit_units |= listed.implicit_units;
        } else if self.file.is_empty() {
            self.file = clip.to_owned();
        }
        if self.implicit_units && !matches!(scale, Scale::Samples) {
            return Err(format!(
                "line {line}: use SOURCE OFFSET (SAMPLES) to identify the offset unit"
            )
            .into());
        }
        Ok(())
    }

    /// None plays the entire interleaved source. A selected side is a mono clip.
    pub fn channel(&self, channels: u16, line: usize) -> Result<Option<u8>> {
        match (channels, self.channel) {
            (1, None | Some(Channel::First)) | (2, Some(Channel::Stereo)) => Ok(None),
            (2, Some(Channel::First | Channel::Left)) => Ok(Some(0)),
            (2, Some(Channel::Right)) => Ok(Some(1)),
            (2, None) if !self.numbered => Ok(None),
            (2, None) => Err(format!(
                "line {line}: CHANNEL alone is ambiguous for stereo audio. Specify SOURCE CHANNEL as Left, Right or Stereo"
            ).into()),
            _ => Err(format!(
                "line {line}: requested channel unavailable in {channels}-channel audio"
            ).into()),
        }
    }
}
