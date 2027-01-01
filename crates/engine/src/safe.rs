//! Automation Safe: parts of a track that no automation mode writes.
use super::{Result, Session, Track};

/// What is safe by itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    /// The volume, the pan and the mute of the track.
    Output,
    /// The send in this slot, with all it has.
    Send(usize),
    /// The controls of the plug-in in this slot.
    Insert(usize),
}
impl Track {
    pub fn is_safe(&self, part: Part) -> bool {
        match part {
            Part::Output => self.props.automation.safe,
            Part::Send(n) => self.routing.sends.get(n).is_some_and(|s| s.safe),
            Part::Insert(n) => self.inserts.get(n).is_some_and(|i| i.safe),
        }
    }
    /// The same track with nothing safe, which sounds alike.
    #[must_use]
    pub fn unguarded(&self) -> Self {
        let mut track = self.clone();
        track.unguard();
        track
    }
    /// Has nothing safe any more. Returns whether it had.
    pub fn unguard(&mut self) -> bool {
        let output = std::iter::once(&mut self.props.automation.safe);
        let sends = self.routing.sends.iter_mut().map(|s| &mut s.safe);
        let inserts = self.inserts.iter_mut().map(|i| &mut i.safe);
        let all = output.chain(sends).chain(inserts);
        all.fold(false, |any, own| std::mem::take(own) | any)
    }
}
impl Session {
    pub fn set_safe(&mut self, track: usize, part: Part, on: bool) -> Result<()> {
        let track = self.tracks.get_mut(track).ok_or("unknown track")?;
        let own = match part {
            Part::Output => Some(&mut track.props.automation.safe),
            Part::Send(n) => track.routing.sends.get_mut(n).map(|s| &mut s.safe),
            Part::Insert(n) => track.inserts.get_mut(n).map(|i| &mut i.safe),
        };
        *own.ok_or("this slot is empty")? = on;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Send, plugins::Insert};

    const PARTS: [Part; 3] = [Part::Output, Part::Send(0), Part::Insert(0)];

    fn track() -> Track {
        let mut track = Track::auxiliary("Verb".into());
        track.routing.sends = vec![Send::default()];
        track.inserts = vec![Insert::default()];
        track
    }
    fn doc() -> Session {
        let empty = r#"{"version":1,"sample_rate":48000,"tracks":[]}"#;
        let mut doc = serde_json::from_str::<Session>(empty).unwrap();
        doc.tracks = vec![track()];
        doc
    }

    #[test]
    fn what_is_safe_is_kept_and_leaves_no_trace_while_it_is_off() -> Result<()> {
        let mut doc = doc();
        let plain = serde_json::to_string(&doc)?;
        assert!(!plain.contains("safe"));
        for part in PARTS {
            doc.set_safe(0, part, true)?;
            let own = |doc: &Session| PARTS.map(|p| doc.tracks[0].is_safe(p));
            assert_eq!(own(&doc), PARTS.map(|p| p == part));
            let text = serde_json::to_string(&doc)?;
            assert_eq!(serde_json::from_str::<Session>(&text)?, doc);
            doc.set_safe(0, part, false)?;
            assert_eq!(serde_json::to_string(&doc)?, plain);
        }
        for part in [Part::Send(1), Part::Insert(1)] {
            assert!(doc.set_safe(0, part, true).is_err());
        }
        assert!(doc.set_safe(1, Part::Output, true).is_err());
        Ok(())
    }
    #[test]
    fn it_sounds_the_same_and_has_a_step_of_its_own() -> Result<()> {
        let plain = doc();
        for part in PARTS {
            let mut safe = plain.clone();
            safe.set_safe(0, part, true)?;
            assert!(plain.recolored(&safe));
            assert_eq!(safe.tracks[0].unguarded(), plain.tracks[0]);
            let name = crate::steps::name(&plain, &safe);
            assert_eq!(name, "Automation Safe · Verb");
        }
        Ok(())
    }
    #[test]
    fn frozen_plug_ins_can_be_safe() -> Result<()> {
        let mut doc = doc();
        doc.tracks[0].frozen = Some(Box::new(crate::Frozen {
            more: vec![],
            made: 1,
            lead: 0,
            shift: 0,
            inserts: 1,
            clips: vec![],
        }));
        let mut safe = doc.clone();
        safe.set_safe(0, Part::Insert(0), true)?;
        doc.check_frozen(&safe)?;
        safe.tracks[0].inserts[0].bypass = true;
        assert!(doc.check_frozen(&safe).is_err());
        Ok(())
    }
}
