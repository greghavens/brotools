//! What a written file does not have. Each notice knows its track and how much of it is
//! meant, from where it is made, so that nobody has to read that out of the text.
use std::fmt;

#[derive(Clone, Debug)]
pub(super) struct Owner {
    /// The place of a track in the session that is written, if the file did not have it.
    pub at: Option<usize>,
    /// Where it is in the file, while that is written.
    pub origin: Option<u64>,
    pub name: String,
}
#[derive(Clone, Debug)]
pub(super) enum What {
    Detail(String),
    /// All of the track, and what it is.
    Whole(&'static str),
    /// All of the track, and why.
    Refused(String),
}
#[derive(Clone, Debug)]
pub(super) struct Notice {
    /// None for what concerns the whole session.
    pub owner: Option<Owner>,
    pub what: What,
}
impl Notice {
    pub fn of(at: usize, name: &str, what: What) -> Self {
        let owner = Owner {
            at: Some(at),
            origin: None,
            name: name.into(),
        };
        Self {
            owner: Some(owner),
            what,
        }
    }
    pub fn detail(at: usize, name: &str, what: impl Into<String>) -> Self {
        Self::of(at, name, What::Detail(what.into()))
    }
}
impl From<String> for Notice {
    fn from(text: String) -> Self {
        Self {
            owner: None,
            what: What::Detail(text),
        }
    }
}
impl fmt::Display for What {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Detail(what) | Self::Refused(what) => f.write_str(what),
            Self::Whole(what) => f.write_str(what),
        }
    }
}
impl fmt::Display for Notice {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match (&self.owner, &self.what) {
            (None, what) => what.fmt(f),
            (Some(o), What::Refused(why)) => write!(f, "{} is not added, because {why}", o.name),
            (Some(o), what) => write!(f, "{}: {what}", o.name),
        }
    }
}
