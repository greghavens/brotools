//! The click: when the click tracks sound, and how they count off.
use super::*;
use brotools_engine::{
    Song, Track,
    midi::Event,
    plugins::{Insert, Role},
};
use rulers::Bars;
use std::borrow::Cow;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum When {
    #[default]
    Always,
    Recording,
    CountOff,
}
impl When {
    pub const ALL: [(Self, &str); 3] = [
        (Self::Always, "During Play and Record"),
        (Self::Recording, "Only During Record"),
        (Self::CountOff, "Only During Countoff"),
    ];
}
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Click {
    pub on: bool,
    pub when: When,
    /// The running playback is a take.
    pub records: bool,
}
impl Default for Click {
    fn default() -> Self {
        Self {
            on: true,
            when: When::default(),
            records: false,
        }
    }
}
impl Click {
    /// Whether it sounds while the timeline runs.
    fn sounds(&self) -> bool {
        self.on
            && match self.when {
                When::Always => true,
                When::Recording => self.records,
                When::CountOff => false,
            }
    }
    /// Whether it sounds in a count-off.
    fn counts(&self) -> bool {
        self.on && (self.records || self.when != When::Recording)
    }
    /// An insert as it is to be heard in playback.
    pub fn heard<'a>(&self, insert: &'a Insert) -> Cow<'a, Insert> {
        quiet(insert, !self.sounds())
    }
    /// The same in the count-off, where nothing else makes a sound.
    pub fn counted<'a>(&self, insert: &'a Insert) -> Cow<'a, Insert> {
        let mut insert = quiet(insert, !self.counts());
        if insert.plugin == "signal" {
            live::still(insert.to_mut());
        }
        insert
    }
    /// Has a player that has not begun yet sound its clicks as they are to be
    /// heard. They can still be turned on or off while it plays.
    pub fn wire(&self, doc: &Session, all: &brotools_engine::plugins::Controls) {
        for (track, live) in doc.tracks.iter().zip(all.iter()) {
            for (insert, live) in track.inserts.iter().zip(live) {
                if let Some(live) = live.as_ref().filter(|_| insert.role() == Some(Role::Beats)) {
                    live.update(&self.heard(&track.insert_heard(insert)));
                }
            }
        }
    }
}
/// Without its click, if `off`.
fn quiet(insert: &Insert, off: bool) -> Cow<'_, Insert> {
    let moves = insert.moves.contains_key(brotools_engine::plugins::BYPASS);
    if !off || insert.bypass && !moves || insert.role() != Some(Role::Beats) {
        return Cow::Borrowed(insert);
    }
    let mut insert = insert.clone();
    insert.bypass = true;
    // Its automation would open it again.
    insert.moves.remove(brotools_engine::plugins::BYPASS);
    Cow::Owned(insert)
}
/// Inserts at the top whose sound is frozen.
pub(super) fn held(track: &Track) -> usize {
    track.frozen.as_ref().map_or(0, |f| f.inserts)
}
/// Tracks with a click, which may be bypassed until later.
pub(super) fn clicking(doc: &Session) -> std::collections::BTreeSet<usize> {
    let clicks = |i: &Insert| i.role() == Some(Role::Beats);
    let own = |t: &Track| !t.props.inactive && t.inserts.iter().skip(held(t)).any(clicks);
    let tracks = doc.tracks.iter().enumerate();
    tracks.filter(|(_, t)| own(t)).map(|(i, _)| i).collect()
}
/// The click tracks alone, with what they sound through, over a count-off of
/// `frames` in the meter and the tempo that hold at `at`.
fn counting(doc: &Session, bars: &Bars, at: u64, frames: u64) -> Option<Session> {
    let tracks = clicking(doc);
    if tracks.is_empty() || frames == 0 {
        return None;
    }
    let sign = |kind, data| Event {
        tick: 0,
        status: 0xff,
        meta: Some(kind),
        data,
        was: None,
    };
    let (beats, unit, micros) = bars.pace(at);
    let [_, tempo @ ..] = micros.to_be_bytes();
    let mut live = Cow::Borrowed(doc);
    for &i in tracks.iter().filter(|&&i| doc.tracks[i].frozen.is_some()) {
        // Only what is not frozen goes on by itself.
        let track = &mut live.to_mut().tracks[i];
        track.inserts.drain(..held(track));
        track.frozen = None;
    }
    // It counts by a clock of its own, so what moves waits where it will begin.
    let moving = doc.tracks.iter().enumerate();
    for (i, _) in moving.filter(|(_, t)| t.has_moving_plugins()) {
        let all = &mut live.to_mut().tracks[i].inserts;
        all.iter_mut().for_each(|insert| insert.settle(at));
    }
    let mut own = live.stripped(&tracks).0;
    own.song = Some(std::sync::Arc::new(Song {
        start: 0,
        // Beats of any meter are whole ticks, so the last bar is no shorter.
        ppq: 1 << 14,
        events: vec![
            sign(0x51, tempo.to_vec()),
            sign(0x58, vec![beats, unit.max(1).ilog2() as u8, 24, 8]),
        ],
        spread: vec![],
        was: vec![],
    }));
    // The beat behind the last bar is the first of the session.
    own.minimum_frames = Some(frames - 1);
    Some(own)
}

/// The last count-off. Its player goes on through edits as it began, and only
/// its faders and controls follow the session.
#[derive(Default)]
pub(super) struct Counted {
    pub beats: u64,
    pub frames: u64,
    /// Where the session goes on behind it.
    at: u64,
    /// The strips it plays through, and how many frozen inserts each left out.
    strips: Vec<(Track, usize)>,
    /// Where those went in the session.
    trail: plugins::Trail,
}
impl Counted {
    pub fn follow(&mut self, trail: &plugins::Trail) {
        self.trail.join(trail);
    }
    /// Sets its faders. `levels` has those of the session, as they are heard.
    pub fn level(&self, levels: &[Track], mixer: &brotools_engine::Mixer) {
        for i in 0..self.strips.len() {
            let level = self.trail.track(i).and_then(|i| levels.get(i));
            if level.is_none_or(|level| !mixer.set(i, level)) {
                // It is gone, or pans in another way now.
                mixer.mute(i);
            }
        }
    }
    /// Sets its plug-in controls. One that is gone is bypassed.
    pub fn wire(&self, doc: &Session, click: &Click, all: &brotools_engine::plugins::Controls) {
        for (i, ((strip, held), live)) in self.strips.iter().zip(all.iter()).enumerate() {
            for (n, (insert, live)) in strip.inserts.iter().zip(live).enumerate() {
                let Some(live) = live else { continue };
                let now = self.trail.insert(i, held + n);
                let now = now.and_then(|(t, n)| {
                    let track = doc.tracks.get(t)?;
                    Some(track.insert_at(track.inserts.get(n)?, self.at))
                });
                match now {
                    Some(now) => live.update(&click.counted(&now)),
                    None => live.update(&Insert {
                        bypass: true,
                        ..insert.clone()
                    }),
                }
            }
        }
    }
}

impl Studio {
    /// What passes before the session plays from `at`.
    pub(super) fn count_in(&mut self, doc: &Session, at: u64) -> stage::Count {
        if self.sync.takes {
            // Its first frame comes exactly where the code has it.
            return stage::Count {
                due: self.sync.due,
                ..Default::default()
            };
        }
        let bars = Bars::new(doc, &self.score);
        let (beats, frames) = self.count.beats(at, self.click.records, &bars);
        // The machines get along meanwhile, or in the silence that takes its place.
        let lead = self.sync.machine_lead(doc.timecode, at, doc.sample_rate);
        let silence = if frames == 0 { lead } else { 0 };
        self.sync
            .set_lead(if lead > 0 { frames + silence } else { 0 });
        let mut own = counting(doc, &bars, at, frames);
        // It can still be turned on while the bars pass.
        for track in own.iter_mut().flat_map(|own| &mut own.tracks) {
            for insert in &mut track.inserts {
                *insert = self.click.counted(insert).into_owned();
            }
        }
        self.counted = Counted {
            beats,
            frames,
            at,
            trail: plugins::Trail::new(doc),
            strips: vec![],
        };
        let player = own.and_then(|own| match self.clicker(doc, own) {
            Ok(player) => Some(player),
            Err(e) => {
                self.status = format!("Error · the count-off is silent: {e}");
                None
            }
        });
        stage::Count {
            frames: frames + silence,
            player,
            due: None,
        }
    }
    fn clicker(&mut self, doc: &Session, own: Session) -> Result<Player> {
        let player = self.sounding(|s| own.metered(&s.path, &mut s.pool))?;
        let levels = self.levels(doc)?;
        let clicks = clicking(doc);
        let strips = own.tracks.into_iter().zip(&doc.tracks).enumerate();
        let strips =
            strips.map(|(i, (own, t))| (own, if clicks.contains(&i) { held(t) } else { 0 }));
        self.counted.strips = strips.collect();
        self.counted.level(&levels, &player.mixer());
        Ok(player)
    }
    /// The Metronome Click button, and Options > Click.
    pub(super) fn turn_click(&mut self) {
        self.click.on ^= true;
        self.update_inserts();
    }
}
/// The first half of the Click/Countoff Options.
pub(super) fn form(click: &mut Click, ui: &mut egui::Ui) {
    ui.label("Click");
    for (when, name) in When::ALL {
        skin::radio_value(ui, &mut click.when, when, name);
    }
    ui.horizontal(|ui| {
        ui.label("Output:");
        ui.add_enabled(false, egui::Button::new("None"))
            .on_disabled_hover_text("Clicks come from the Bro Click plug-in on a click track");
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use brotools_engine::{GainPoint, plugins::spec};

    #[test]
    fn a_count_off_sounds_as_the_click_does_where_playback_begins() -> Result<()> {
        let mut room = hear::tests::Room::new()?;
        let mut all = spec("click").unwrap().params.iter();
        let output = all.find(|p| p.id == "output").unwrap();
        let point = |(frame, value)| GainPoint {
            frame,
            gain: output.spot(value),
            step: false,
        };
        let mut click = Insert::new("click");
        let points = [(0, -40.), (8_000, 0.)].map(point);
        click.moves.insert("output".into(), points.to_vec().into());
        let mut doc = room.studio.doc.clone().unwrap();
        doc.tracks[0].inserts = vec![click];
        room.studio.count.on = true;
        room.studio.doc = Some(doc.clone());
        let made = room.studio.count_in(&doc, 4_000);
        let player = made.player.ok_or("no count-off")?;
        let own = &room.studio.counted.strips[0].0.inserts[0];
        assert!((own.value(output) + 20.).abs() < 0.01 && !own.is_ridden());
        // A control that is turned meanwhile leaves it there.
        room.studio
            .counted
            .wire(&doc, &room.studio.click, &player.controls());
        assert!(player.controls()[0][0].is_some());
        Ok(())
    }
}
