//! Linux hardware control. Call on a worker and only on explicit request.
use alsa::{
    Ctl, Mixer,
    mixer::{Selem, SelemChannelId},
};
use std::{collections::BTreeSet, error::Error};

type Result<T> = std::result::Result<T, Box<dyn Error>>;
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Clock {
    card: String,
    identity: String,
    control: String,
    index: u32,
    sources: Vec<String>,
    selected: u32,
}

pub(super) fn card(endpoint: &str) -> Option<&str> {
    let id = endpoint
        .strip_prefix("alsa:hw:")
        .or_else(|| endpoint.strip_prefix("alsa:plughw:"))?;
    let name = id.split(',').next()?;
    let name = name.strip_prefix("CARD=").unwrap_or(name);
    (name.len() <= 32
        && name.bytes().any(|b| b.is_ascii_alphabetic())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')))
    .then_some(name)
}

impl Clock {
    pub fn available(endpoint: &str) -> bool {
        card(endpoint).is_some()
    }
    pub fn sources(&self) -> &[String] {
        &self.sources
    }
    pub fn selected(&self) -> usize {
        self.selected as usize
    }
    fn validate(&self) -> Result<()> {
        let unique = self.sources.iter().collect::<BTreeSet<_>>();
        if unique.len() != self.sources.len()
            || self.sources.iter().any(|s| s.trim().is_empty())
            || self.selected() >= self.sources.len()
        {
            return Err("ambiguous clock source list".into());
        }
        Ok(())
    }
    fn check_change(&self, expected: &Self, next: usize) -> Result<u32> {
        if self != expected {
            return Err("clock settings changed, read the interface again".into());
        }
        if next >= self.sources.len() {
            return Err("no such clock source".into());
        }
        Ok(next as u32)
    }
    fn read<'a>(mixer: &'a Mixer, name: &str) -> Result<(Self, Selem<'a>)> {
        let info = Ctl::new(name, true)?.card_info()?;
        let mut found = None;
        for control in mixer
            .iter()
            .filter_map(Selem::new)
            .filter(|s| s.is_enumerated())
        {
            let id = control.get_id();
            let label = id.get_name()?;
            if !matches!(
                label,
                "Clock Source" | "Sample Clock Source" | "Sync Source"
            ) {
                continue;
            }
            if found.is_some() {
                return Err("multiple clock selectors, use the interface mixer".into());
            }
            if !(1..=128).contains(&control.get_enum_items()?) {
                return Err("unsupported clock source count".into());
            }
            let state = Self {
                card: name.into(),
                identity: format!("{} {}", info.get_id()?, info.get_longname()?),
                control: label.into(),
                index: id.get_index(),
                sources: control.iter_enum()?.collect::<alsa::Result<Vec<_>>>()?,
                selected: control.get_enum_item(SelemChannelId::mono())?,
            };
            state.validate()?;
            found = Some((state, control));
        }
        found.ok_or_else(|| "no supported ALSA clock source control".into())
    }
    pub fn query(endpoint: &str) -> Result<Self> {
        let name = format!("hw:{}", card(endpoint).ok_or("choose a named ALSA card")?);
        let mixer = Mixer::new(&name, true)?;
        Ok(Self::read(&mixer, &name)?.0)
    }
    pub fn apply(&self, next: usize) -> Result<Self> {
        let mixer = Mixer::new(&self.card, true)?;
        let (before, control) = Self::read(&mixer, &self.card)?;
        let selected = before.check_change(self, next)?;
        if selected == self.selected {
            return Ok(before);
        }
        control.set_enum_item(SelemChannelId::mono(), selected)?;
        let mut expected = self.clone();
        expected.selected = selected;
        let fresh = Mixer::new(&self.card, true)?;
        let after = Self::read(&fresh, &self.card)?.0;
        if after != expected {
            return Err("clock change not confirmed, check the interface".into());
        }
        Ok(after)
    }
}

#[test]
fn a_clock_change_requires_a_named_endpoint_and_the_same_choices() {
    assert_eq!(card("alsa:hw:CARD=Box_1,DEV=0"), Some("Box_1"));
    assert_eq!(card("alsa:plughw:USB,1"), Some("USB"));
    for label in [
        "alsa:default",
        "alsa:hw:0,0",
        "alsa:hw:CARD=",
        "alsa:hw:card/path",
        "jack:hw:Card",
    ] {
        assert!(!Clock::available(label));
    }
    let mut now = Clock {
        card: "hw:Box".into(),
        identity: "Box".into(),
        control: "Clock Source".into(),
        index: 0,
        sources: vec!["Internal".into(), "ADAT".into()],
        selected: 0,
    };
    let expected = now.clone();
    assert!(now.validate().is_ok());
    assert_eq!(now.check_change(&expected, 1).unwrap(), 1);
    assert!(now.check_change(&expected, 2).is_err());
    now.selected = 1;
    assert!(now.check_change(&expected, 1).is_err());
    now.selected = 0;
    now.sources.swap(0, 1);
    assert!(now.check_change(&expected, 1).is_err());
    now.sources[1] = "ADAT".into();
    assert!(now.validate().is_err());
}
