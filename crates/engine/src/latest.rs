//! The latest time of a session. No edit takes anything beyond it. What is there
//! already, in a session from before this rule, stays and can be moved back.
use super::*;

type Span = std::ops::Range<u64>;

impl Session {
    /// Whether `next` may follow on this session. `ends` are the ends of both, as
    /// `end` tells.
    pub fn check_latest(&self, next: &Self, ends: [u64; 2]) -> Result<()> {
        let grows = |now: u64, was: u64| now > LATEST && now > was;
        let beyond = || format!("this would go beyond the longest timeline, {LATEST} samples");
        if grows(ends[1], ends[0])
            || later(&far(self), &far(next))
            || grows(last_point(next), last_point(self))
        {
            return Err(beyond().into());
        }
        if ends[1] <= LATEST {
            return Ok(());
        }
        // Clips are that late already. Others must not follow them there.
        let least = |doc: &Self| doc.minimum_frames.unwrap_or(0);
        if grows(least(next), least(self)) || grows(next.notes_end()?, self.notes_end()?) {
            return Err(beyond().into());
        }
        Location::check_latest(&self.locations, &next.locations)
    }
    /// Where the notes end, without any clips.
    fn notes_end(&self) -> Result<u64> {
        let mut notes = self.clone();
        notes.minimum_frames = None;
        notes.tracks.iter_mut().for_each(|t| t.clips.clear());
        Ok(midi::Score::compile(&notes)?.end)
    }
}
impl Location {
    /// The same for the memory locations, which can lie behind the end.
    pub fn check_latest(old: &[Self], new: &[Self]) -> Result<()> {
        let last = |l: &Self| l.end.unwrap_or(0).max(l.start);
        let known = |l: &Self| old.iter().any(|o| (o.start, o.end) == (l.start, l.end));
        match new.iter().find(|l| last(l) > LATEST && !known(l)) {
            Some(l) => {
                let name = &l.name;
                Err(format!("{name} lies beyond the longest timeline, {LATEST} samples").into())
            }
            None => Ok(()),
        }
    }
}
/// Where the last automation of any track or send is.
fn last_point(doc: &Session) -> u64 {
    let sends = |t: &Track| {
        let own = t.routing.sends.iter();
        let last = own.flat_map(|s| {
            let level = s.gain_points.last().map(|p| p.frame);
            let mute = s.mute_points.last().map(|p| p.frame);
            [level, mute, s.pan_points.last().map(|p| p.frame)]
        });
        last.flatten().max()
    };
    let own = |t: &Track| {
        let level = t.gain_points.last().map(|p| p.frame);
        let mute = t.mute_points.last().map(|p| p.frame);
        let pan = t.pan_points.last().map(|p| p.frame);
        [level, mute, pan, sends(t)].into_iter().flatten().max()
    };
    doc.tracks.iter().filter_map(own).max().unwrap_or(0)
}
/// The clips that end too late, by what they play.
fn far(doc: &Session) -> BTreeMap<&Path, Vec<Span>> {
    let mut all = BTreeMap::<_, Vec<_>>::new();
    for clip in doc.tracks.iter().flat_map(Track::recordings) {
        let end = clip.start.saturating_add(clip.frames);
        if end > LATEST {
            let own = all.entry(&*clip.media).or_default();
            own.push(clip.start..end);
        }
    }
    all.values_mut().for_each(|a| a.sort_by_key(|s| s.start));
    all
}
/// Whether any of them went on, or there are more of them. Parts of what was there
/// count as that, but no two for the same part. A clip that is gone can be another
/// one that came back a bit.
fn later(old: &BTreeMap<&Path, Vec<Span>>, new: &BTreeMap<&Path, Vec<Span>>) -> bool {
    new.iter().any(|(media, new)| {
        let mut old = old.get(media).cloned().unwrap_or_default();
        // What has not changed is no part of anything else.
        let mut same = BTreeMap::<(u64, u64), usize>::new();
        for own in &old {
            *same.entry((own.start, own.end)).or_default() += 1;
        }
        let mut new = new.clone();
        let mut take = |s: &Span| match same.get_mut(&(s.start, s.end)) {
            Some(count) if *count > 0 => {
                *count -= 1;
                true
            }
            _ => false,
        };
        new.retain(|s| !take(s));
        // Now it counts only those that are not found again.
        old.retain(|s| take(s));
        // Those that begin by now, the nearest end first, and up to where each has
        // its parts already.
        let mut there = BTreeMap::<(u64, usize), u64>::new();
        let mut next = old.iter().enumerate().peekable();
        let mut left = vec![true; old.len()];
        let mut moved = vec![];
        for part in &new {
            while let Some((n, own)) = next.next_if(|(_, own)| own.start <= part.start) {
                there.insert((own.end, n), own.start);
            }
            let mut fits = there.range_mut((part.end, 0)..);
            match fits.find(|(_, taken)| **taken <= part.start) {
                Some((&(_, n), taken)) => (*taken, left[n]) = (part.end, false),
                None => moved.push(part.end),
            }
        }
        let left = old.iter().zip(left).filter(|(_, left)| *left);
        let mut left = left.map(|(own, _)| own.end).collect::<Vec<_>>();
        for ends in [&mut moved, &mut left] {
            ends.sort_unstable_by(|a, b| b.cmp(a));
        }
        moved.len() > left.len() || moved.iter().zip(left).any(|(now, was)| *now > was)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clip(start: u64, frames: u64) -> Clip {
        Clip {
            muted: false,
            sha256: None,
            media: "a.wav".into(),
            right: None,
            start,
            offset: 0,
            frames,
            fades: None,
            gain: 1.,
            props: Default::default(),
        }
    }
    fn session(clips: &[(u64, u64)]) -> Session {
        let mut track = Track::auxiliary("A".into());
        track.routing.auxiliary = false;
        track.clips = clips.iter().map(|c| clip(c.0, c.1)).collect();
        let text = r#"{"version":1,"sample_rate":48000,"tracks":[]}"#;
        let mut doc = serde_json::from_str::<Session>(text).unwrap();
        doc.tracks.push(track);
        doc
    }
    fn allowed(old: &Session, new: &Session) -> bool {
        let ends = [old, new].map(|d| d.end().unwrap());
        old.check_latest(new, ends).is_ok()
    }

    #[test]
    fn nothing_goes_beyond_the_latest_time() {
        let now = session(&[(0, 100)]);
        for (clips, fine) in [
            (&[(LATEST - 100, 100)][..], true),
            (&[(LATEST - 99, 100)], false),
            (&[(0, 100), (u64::MAX - 100, 100)], false),
        ] {
            assert_eq!(allowed(&now, &session(clips)), fine, "{clips:?}");
        }
        let mut long = now.clone();
        long.minimum_frames = Some(LATEST);
        assert!(allowed(&now, &long));
        long.minimum_frames = Some(LATEST + 1);
        assert!(!allowed(&now, &long));
        // What makes no session longer counts too.
        let mut drawn = now.clone();
        let point = |frame| GainPoint {
            frame,
            gain: 1.,
            step: false,
        };
        drawn.tracks[0].gain_points = [point(0), point(LATEST + 1)].into();
        assert!(!allowed(&now, &drawn) && allowed(&drawn, &drawn) && allowed(&drawn, &now));
    }
    #[test]
    fn what_is_later_already_can_stay_and_come_back() {
        let far = 1_000_000_000_000_000_000;
        let now = session(&[(0, 100), (far, 100)]);
        for (clips, fine) in [
            // The same, cut in two, trimmed, or gone.
            (&[(0, 100), (far, 100)][..], true),
            (&[(0, 100), (far, 40), (far + 40, 60)], true),
            (&[(0, 100), (far + 10, 50)], true),
            (&[(0, 100)], true),
            // On its way back, all of it or a bit.
            (&[(0, 100), (200, 100)], true),
            (&[(0, 100), (far - 1, 100)], true),
            (&[(0, 100), (far - 5_000, 100)], true),
            (&[(LATEST - 100, 100), (far, 100)], true),
            // On, longer, twice, or another one that goes there.
            (&[(0, 100), (far + 1, 100)], false),
            (&[(0, 100), (far, 101)], false),
            (&[(0, 100), (far, 100), (far - 500, 100)], false),
            (&[(far - 500, 100), (far, 100)], false),
            // The very same again, or parts of it that overlap.
            (&[(0, 100), (far, 100), (far, 100)], false),
            (&[(0, 100), (far, 100), (far + 20, 10)], false),
            (&[(0, 100), (far, 60), (far + 40, 60)], false),
        ] {
            assert_eq!(allowed(&now, &session(clips)), fine, "{clips:?}");
        }
        // Only the longer one of two is cut. The other is as it was.
        for short in [60, 40, 30] {
            let two = session(&[(far, 100), (far, short)]);
            let cut = session(&[(far, 40), (far + 40, 60), (far, short)]);
            assert!(allowed(&two, &cut), "{short}");
            let more = session(&[(far, 40), (far + 40, 60), (far, short), (far, short)]);
            assert!(!allowed(&two, &more), "{short}");
        }
        // As many as there were, such as both sides of a pair, cut or not.
        let pair = session(&[(far, 100), (far, 100), (far + 10, 50)]);
        for (clips, fine) in [
            (&[(far, 100), (far, 100), (far + 10, 50)][..], true),
            (
                &[(far, 40), (far, 40), (far + 40, 60), (far + 40, 60)],
                true,
            ),
            (&[(far, 100), (far, 100), (far + 10, 51)], false),
            (
                &[(far, 100), (far, 100), (far + 10, 50), (far + 10, 50)],
                false,
            ),
        ] {
            assert_eq!(allowed(&pair, &session(clips)), fine, "{clips:?}");
        }
        let at = |start| Location {
            number: 1,
            name: "One".into(),
            start,
            end: None,
            comments: String::new(),
            general: Default::default(),
        };
        let check = |old: &[Location], new: &[Location]| Location::check_latest(old, new).is_ok();
        assert!(check(&[], &[at(LATEST)]) && !check(&[], &[at(LATEST + 1)]));
        assert!(check(&[at(far)], &[at(5), at(far)]) && !check(&[at(far)], &[at(far - 1)]));
    }
}
