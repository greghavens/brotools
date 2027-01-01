//! What a session plays into the key inputs of live strips. The tracks that are
//! listened to are played a second time, just ahead of each block, as the
//! strips come before the player that takes in what they send.
use super::{
    Feed, Frame, MediaPool, Player, Result, Session, assets,
    automation::{Lane, Points, Trim, Trims},
    plugins::Pad,
    routing, schedule, takes,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

pub(super) struct Keys {
    /// Follows the faders and the plug-in controls of the one it belongs to.
    player: Player,
    /// These come as late as they are heard.
    pads: Vec<(usize, Pad)>,
    /// Nobody listens to its mix.
    spare: Vec<Frame>,
}
impl Session {
    /// The tracks that plug-ins on these tracks, or on what those lead to, have
    /// as their key inputs.
    pub fn key_sources(&self, heard: &BTreeSet<usize>) -> BTreeSet<usize> {
        let bare = self.stripped(heard).0;
        let inserts = bare.tracks.iter().flat_map(|t| &t.inserts);
        let names = inserts.filter_map(|i| i.key.as_ref());
        let names = names.collect::<BTreeSet<_>>();
        let tracks = self.tracks.iter().enumerate();
        let found = tracks.filter(|(_, t)| names.iter().any(|n| t.answers_to(n)));
        found.map(|(i, _)| i).collect()
    }
    /// These and all tracks that can be heard in them.
    fn upstream(&self, sources: &BTreeSet<usize>) -> BTreeSet<usize> {
        let mut into = BTreeMap::<&str, Vec<usize>>::new();
        let places = self.tracks.iter().enumerate();
        let places = places.filter(|(_, t)| t.routing.exit.is_none() && !t.props.aside);
        let places = places.map(|(i, t)| (t.name.as_str(), i));
        let places = places.collect::<BTreeMap<_, _>>();
        // What goes to a frozen bus is in its audio already.
        let frozen = |bus: &String| {
            let place = places.get(bus.as_str());
            place.is_some_and(|&i| self.tracks[i].routing.frozen)
        };
        for (i, t) in self.tracks.iter().enumerate() {
            let sends = t.routing.sends.iter().map(|s| &s.bus);
            let buses = sends.chain(&t.routing.output);
            for bus in buses.filter(|bus| !frozen(bus)) {
                into.entry(bus).or_default().push(i);
            }
            for key in t.inserts.iter().filter_map(|insert| insert.key.as_ref()) {
                let source = places.get(key.as_str());
                into.entry(&t.name).or_default().extend(source);
            }
        }
        let mut kept = sources.clone();
        let mut next = sources.iter().copied().collect::<Vec<_>>();
        while let Some(i) = next.pop() {
            let from = into.get(self.tracks[i].name.as_str());
            next.extend(from.into_iter().flatten().filter(|&&n| kept.insert(n)));
        }
        kept
    }
    /// Has `player`, which was made from this session, play these tracks for
    /// key inputs too, in blocks of up to `most` frames.
    pub fn add_keys(
        &self,
        player: &mut Player,
        path: &Path,
        pool: &mut MediaPool,
        sources: &BTreeSet<usize>,
        most: usize,
    ) -> Result<()> {
        if sources.is_empty() {
            return Ok(());
        }
        if sources.iter().any(|&i| i >= self.tracks.len()) {
            return Err("unknown key track".into());
        }
        let stamp = pool.sources();
        let own = self.hosted(pool, pool.how);
        let files = assets::listed(&own)?;
        let mut doc = own.heard()?.played()?.into_owned();
        // Of a surround bus they hear a strip that is made for them.
        let ear = |i: usize| doc.tracks.iter().position(|t| t.routing.ear == Some(i));
        let sources = &sources.iter().map(|&i| ear(i).unwrap_or(i)).collect();
        // Lanes that nobody hears have no plug-ins in the player either.
        let asleep = takes::asleep(&doc.tracks);
        for (t, asleep) in std::iter::zip(&mut doc.tracks, asleep) {
            if asleep {
                t.inserts.clear();
            }
        }
        let kept = doc.upstream(sources);
        let names = kept.iter().map(|&i| doc.tracks[i].name.clone());
        let names = names.collect::<BTreeSet<_>>();
        let mut numbers = 0..;
        let mut sends = vec![];
        for (i, t) in doc.tracks.iter_mut().enumerate() {
            if !kept.contains(&i) {
                t.inserts.clear();
            }
            t.routing.sends.retain(|s| {
                let kept = names.contains(&s.bus);
                sends.extend(numbers.next().filter(|_| kept));
                kept
            });
            t.routing.output.take_if(|name| !names.contains(name));
            // Mutes come from the mixer. A muted lane that is listened to has
            // its plug-ins.
            t.mute = false;
        }
        let mut own = doc.plan_heard(path, pool, true, &files, player.end)?;
        own.stamp = stamp;
        if own.graph.is_none() {
            own.graph =
                routing::Graph::compile(&doc.tracks, true, own.rate, doc.grouping.uncompensated)?.0;
        }
        own.regions.retain(|r| kept.contains(&r.track));
        own.schedule = schedule::Schedule::compile(&own.regions);
        own.mixer = player.mixer.clone();
        let graph = own.graph.as_mut().ok_or("missing routing graph")?;
        graph.direct_capture = false;
        graph.name_sends(&sends);
        let whole = if pool.raw_keys && self.is_compensated() {
            0
        } else {
            player.latency()
        };
        let late = |&i: &usize| (i, Pad::new(whole.saturating_sub(graph.late[i])));
        let pads = sources.iter().map(late).collect();
        own.tap = Some(Feed::new(&doc.tracks, sources, most));
        // Of two the older one counts, or nobody would look again.
        if own.stamp != player.stamp && pool.sources() == player.stamp {
            player.stamp = own.stamp;
        }
        player.keys = Some(Box::new(Keys {
            player: own,
            pads,
            spare: vec![[0.; 2]; most],
        }));
        // Both follow one reading of the faders, which this keeps. The first
        // counts as it is.
        player.enable_monitoring();
        player.fresh = true;
        Ok(())
    }
}
impl Keys {
    pub fn set_loop(&mut self, range: Option<std::ops::Range<u64>>) {
        // The end is the same, so the range fits here too.
        self.player.repeat = range;
    }
    /// Takes the faders and controls that its owner has read.
    pub fn follow(&mut self, graph: Option<&routing::Graph>, trims: Option<&[Trims]>) {
        if let (Some(own), Some(graph)) = (&mut self.player.graph, graph) {
            own.follow(graph);
        }
        if let (Some(own), Some(trims)) = (&mut self.player.monitor, trims) {
            for (own, trim) in own.iter_mut().zip(trims) {
                *own = *trim;
            }
        }
    }
    pub fn expect_curves(&mut self) -> Result<()> {
        self.player.expect_curves()
    }
    /// Takes this curve along with its owner.
    pub fn player(&self) -> &Player {
        &self.player
    }
    pub fn player_mut(&mut self) -> &mut Player {
        &mut self.player
    }
    pub fn change_pans(&mut self, new: &mut [(usize, Lane)], heard: bool) {
        self.player.change_pans(new, heard);
    }
    pub fn change_sends(&mut self, new: &mut [([usize; 2], [Lane; 2])], heard: bool) {
        self.player.change_sends(new, heard);
    }
    pub fn change_gates(&mut self, new: &mut [(usize, Lane)], heard: bool) {
        self.player.change_gates(new, heard);
    }
    pub fn change_curve(&mut self, i: usize, new: &mut Points, heard: bool) {
        self.player.change_curve(i, new, heard);
    }
    pub fn seek(&mut self, frame: u64) {
        self.player.seek(frame);
        self.pads.iter_mut().for_each(|p| p.1.reset());
    }
    pub fn approach(&mut self, frame: u64) {
        self.player.approach(frame);
        self.pads.iter_mut().for_each(|p| p.1.reset());
    }
    pub fn end_at(&mut self, frame: u64) {
        self.player.end_at(frame);
    }
    pub fn rest_at(&mut self, frame: u64) {
        self.player.rest_at(frame);
    }
    pub fn turn(&mut self, playing: bool) {
        self.player.playing = playing;
    }
    pub fn enable_monitoring(&mut self) {
        self.player.enable_monitoring();
    }
}
impl Player {
    /// What it will play into key inputs in the next `count` frames. Render
    /// those right after, with live inputs, as it goes on after the end only
    /// with those. The keys go on there in any case.
    pub fn render_keys(&mut self, count: usize) -> Option<&Feed> {
        self.keys.as_mut()?.player.tap.as_mut()?.clear();
        let runs = self.playing || self.finished();
        if runs {
            self.aim();
            self.aimed = true;
        }
        let keys = self.keys.as_mut()?;
        let count = count.min(keys.spare.len());
        keys.follow(self.graph.as_ref(), self.monitor.as_deref());
        keys.player.playing = runs;
        keys.player.render(&mut keys.spare[..count]);
        self.lost.keys = keys.player.take_gaps() > 0 || keys.player.lost.lacked;
        let tap = keys.player.tap.as_mut()?;
        if runs {
            for (i, pad) in keys.pads.iter_mut().filter(|p| !p.1.is_empty()) {
                for x in tap
                    .part(crate::routing::Address::Track(*i), 0, count)
                    .into_iter()
                    .flatten()
                {
                    *x = pad.step(*x);
                }
            }
        }
        Some(tap)
    }
}
/// The gate of a strip. Keys are taken ahead of the fader, but a mute holds.
pub(super) fn tap(to: &mut [Frame], from: &[Frame], gate: Trim, offset: usize) {
    for (n, (x, src)) in to.iter_mut().zip(from).enumerate() {
        let gate = gate.at(offset + n + 1)[0];
        *x = src.map(|x| x * gate);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// What waits to line up with later tracks is of the old place.
    #[test]
    fn a_pre_roll_brings_nothing_along_into_the_keys() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("mix.json");
        let files = ["Source", "Late"].map(|name| dir.path().join(format!("{name}.wav")));
        for file in &files {
            let spec = hound::WavSpec {
                channels: 1,
                sample_rate: 48_000,
                bits_per_sample: 32,
                sample_format: hound::SampleFormat::Float,
            };
            let mut w = hound::WavWriter::create(file, spec)?;
            (0..48_000).try_for_each(|n| w.write_sample(if n < 24_000 { 0.5f32 } else { 0. }))?;
            w.finalize()?;
        }
        let mut doc = Session::stems(&path, &files)?;
        let mut late = crate::plugins::Insert::new("pitch");
        let params = crate::plugins::spec("pitch").unwrap().params.iter();
        late.set(params.clone().find(|p| p.structural).unwrap(), 40.);
        doc.tracks[1].inserts = vec![late];
        let mut pool = MediaPool::default();
        for approaches in [false, true] {
            let mut player = doc.metered(&path, &mut pool)?;
            doc.add_keys(&mut player, &path, &mut pool, &[0].into(), 512)?;
            assert!(player.latency() > 512);
            player.set_loop(Some(40_000..48_000))?;
            player.play();
            let mut out = [[0.; 2]; 512];
            let mut heard = |player: &mut Player| {
                player.render_keys(512);
                let keys = player.keys.as_mut().unwrap();
                let tap = keys.player.tap.as_mut().unwrap();
                let part = tap.part(crate::routing::Address::Track(0), 0, 512);
                let loud = part.into_iter().flatten().any(|x| x[0] != 0.);
                player.render(&mut out);
                loud
            };
            player.approach(0);
            assert!((0..12).fold(false, |all, _| heard(&mut player) || all));
            match approaches {
                true => player.approach(30_000),
                false => player.seek(40_000),
            }
            assert!((0..12).all(|_| !heard(&mut player)), "{approaches}");
        }
        Ok(())
    }
}

#[test]
fn a_playlist_aside_stands_in_for_no_key_track() -> Result<()> {
    use crate::{Track, plugins};
    let keyed = |name: &str| {
        let mut track = Track::blank(name);
        let mut gate = plugins::Insert::new("gate");
        gate.key = Some("Kick".into());
        track.inserts = vec![gate];
        track
    };
    let plain = r#"{"version":1,"sample_rate":48000,"tracks":[]}"#;
    let mut doc: Session = serde_json::from_str(plain)?;
    doc.tracks = vec![Track::blank("Kick"), keyed("Bass")];
    doc.new_playlists(&BTreeSet::from([0]), None, false)?;
    // The playlist aside is called Kick now. So is a track in an old session.
    doc.tracks.insert(0, Track::blank("Kick"));
    let bass = doc.tracks.iter().position(|t| t.name == "Bass").unwrap();
    doc.tracks[bass].inserts[0].key = Some("Kick".into());
    assert!(doc.is_aside(2));
    assert_eq!(doc.upstream(&BTreeSet::from([bass])), [0, bass].into());
    Ok(())
}
