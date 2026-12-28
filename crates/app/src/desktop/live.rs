//! A take on the armed tracks while the rest of the session plays. Nothing may
//! rebuild the session until the take has its place in it.
use super::*;
use brotools_engine::{Clip, Track};
use listen::Listen;
use multitrack::{Armed, Gains, Inputs, Multitrack, TrackTake};
use record::Passes;
use std::{collections::BTreeSet, ops::Range};

pub(super) const BUSY: &str = "stop recording first";
/// The picture of a running take holds this many columns a second.
const COLUMNS: u32 = 20;

#[derive(Clone, Copy, Default, PartialEq)]
pub(super) enum Mode {
    #[default]
    Normal,
    /// Pass after pass over the selection until stopped.
    Loop,
}
#[derive(Default)]
pub(super) struct Tape {
    pub mode: Mode,
    /// The next Play records.
    pub ready: bool,
    pub live: Option<Live>,
}
struct Lane {
    track: usize,
    stereo: bool,
    /// Loudest samples of each column.
    loud: Vec<[f32; 2]>,
}
/// Opens the armed inputs and, next to them, those that are only heard.
type Asked<'a> = (&'a [Armed], &'a [Listen]);
/// Clips for one track, or why there are none.
type Placed = (TrackTake, std::result::Result<Vec<Clip>, String>);
type Written = (Vec<Placed>, Vec<(usize, String)>);
pub(super) struct Live {
    /// Gone once the files are being finished.
    take: Option<Multitrack>,
    /// Must outlive the take, so nothing else may end it.
    ctrl: Arc<Control>,
    lanes: Vec<Lane>,
    /// Tracks that are not recorded, but may be heard.
    also: Vec<Listen>,
    /// Those said to have an input the device lacks.
    told: BTreeSet<usize>,
    pub start: u64,
    at: u64,
    rate: u32,
    /// Length of the session before the take.
    end: u64,
    stopping: Option<Instant>,
    /// Nothing of the take is wanted.
    cancelled: bool,
    pass: u32,
    written: Option<thread::JoinHandle<Written>>,
}
impl Live {
    /// Playback stops where it is, and the take ends with what was heard.
    pub fn stop(&mut self) {
        if self.stopping.is_none() {
            self.stopping = Some(Instant::now());
            self.ctrl.command.store(PAUSE, SeqCst);
        }
    }
    /// Stops and gives up the audio. Too late once the files are finished.
    pub fn cancel(&mut self) {
        if self.take.is_some() {
            self.cancelled = true;
            self.stop();
        }
    }
    /// Takes in what was captured since the last call.
    fn follow(&mut self, meters: &mut mix::Meters, doc: &Session, solo: &solo::Solo) {
        let Some(take) = &self.take else { return };
        let (at, pass) = take.pass_position();
        self.at = at;
        let pass = pass.map_or(1, |p| p.0);
        if pass != self.pass {
            // Each pass draws over the last one.
            self.pass = pass;
            self.lanes.iter_mut().for_each(|l| l.loud.clear());
        }
        let column = (self.at - self.start) * u64::from(COLUMNS) / u64::from(self.rate);
        for (n, lane) in self.lanes.iter_mut().enumerate() {
            let Some(track) = doc.tracks.get(lane.track) else {
                continue;
            };
            let mut peaks = take.peaks(n);
            if !lane.stereo {
                peaks[1] = peaks[0];
            }
            let gains = heard(track, lane.stereo, solo.hides(lane.track, track));
            if let Some(levels) = take.levels() {
                levels.set(n, gains);
                meters.feed(lane.track, [peaks, levels.take(n)[1]]);
            }
            let last = lane.loud.last().copied().unwrap_or_default();
            // A late frame leaves no hole in the picture.
            while (lane.loud.len() as u64) < column {
                lane.loud.push(last);
            }
            match lane.loud.get_mut(column as usize) {
                Some(kept) => *kept = [0, 1].map(|s| kept[s].max(peaks[s])),
                None => lane.loud.push(peaks),
            }
        }
    }
    /// Tracks in Input Only hear their inputs, recorded or not.
    /// Returns one that newly turned out to lack its input.
    fn hear(
        &mut self,
        meters: &mut mix::Meters,
        doc: &Session,
        solo: &solo::Solo,
        arm: &arm::Arm,
    ) -> Option<usize> {
        let take = self.take.as_ref()?;
        let levels = take.levels()?;
        let mut lacks = None;
        for (n, listen) in (self.lanes.len()..).zip(&self.also) {
            let Some(track) = doc.tracks.get(listen.track) else {
                continue;
            };
            let on = arm.only().contains(&listen.track);
            let gains = heard(track, hear::stereo(listen), solo.hides(listen.track, track));
            levels.set(n, if on { gains } else { Gains::default() });
            let peaks = levels.take(n);
            if on {
                meters.feed(listen.track, peaks);
                if !take.reaches(listen.inputs) && self.told.insert(listen.track) {
                    lacks = Some(listen.track);
                }
            }
        }
        lacks
    }
    /// The growing clip on one lane.
    pub fn draw(&self, p: &egui::Painter, i: usize, lane: Rect, x: impl Fn(u64) -> f32) {
        let Some(own) = self.lanes.iter().find(|l| l.track == i) else {
            return;
        };
        let whole =
            Rect::from_x_y_ranges(x(self.start)..=x(self.at), lane.y_range()).shrink2(vec2(0., 1.));
        let rect = whole.intersect(lane);
        if !rect.is_positive() {
            return;
        }
        p.rect_filled(rect, 1., C::from_rgb(150, 44, 44));
        let sides = if own.stereo { 2 } else { 1 };
        let tall = rect.height() / sides as f32;
        let place = |n: usize| x(self.start + n as u64 * u64::from(self.rate) / u64::from(COLUMNS));
        for side in 0..sides {
            let mid = rect.top() + (side as f32 + 0.5) * tall;
            let mut from = 0;
            while from < own.loud.len() {
                let left = place(from);
                let mut loud = own.loud[from][side];
                from += 1;
                while from < own.loud.len() && place(from) < left + 1. {
                    loud = loud.max(own.loud[from][side]);
                    from += 1;
                }
                let column =
                    Rect::from_x_y_ranges(left..=place(from).max(left + 1.), rect.y_range());
                let column = column.intersect(rect);
                if column.is_positive() {
                    let reach = loud.min(1.) * (tall / 2. - 2.);
                    let bar =
                        Rect::from_x_y_ranges(column.x_range(), mid - reach..=mid + reach.max(0.5));
                    p.rect_filled(bar, 0., C::from_gray(16));
                }
            }
        }
    }
}

/// The way from the inputs to the outputs behind the fader, as far as
/// monitoring without the strip's plug-ins can follow it.
pub(super) fn heard(track: &Track, stereo: bool, hidden: bool) -> Gains {
    if track.mute || hidden || !track.gain.is_finite() {
        return Gains::default();
    }
    let through = match stereo {
        true => [[1., 0.], [0., 1.]],
        false => [[1.; 2], [0.; 2]],
    };
    let mut sides = track.pan.map_or(through, |p| p.spread());
    if !stereo {
        sides[1] = [0.; 2];
    }
    let b = track.balance.clamp(-1., 1.);
    let level = [(1. - b).min(1.), (1. + b).min(1.)].map(|g| g * track.gain);
    sides.map(|side| [side[0] * level[0], side[1] * level[1]])
}
/// What plays during a take. The input stands in for the whole strip of each
/// armed track, so nothing of that strip may sound or show a level.
fn backing(doc: &Session, armed: &BTreeSet<usize>, range: Range<u64>) -> Result<Session> {
    let mut rest = doc.clone();
    rest.allow_locked(|d| d.clear_range(armed, range, false))?;
    for &i in armed {
        rest.tracks[i].inserts.clear();
        rest.tracks[i].routing.sends.clear();
    }
    Ok(rest)
}
/// A name every system accepts for a file.
fn plain(name: &str) -> String {
    let odd = |c: char| c.is_control() || r#"\/:*?"<>|"#.contains(c);
    let name = name.replace(odd, "_");
    match name.trim().trim_matches('.') {
        "" => "Audio".into(),
        name => name.chars().take(100).collect(),
    }
}
fn clips(take: &TrackTake, project: &Path) -> Result<Vec<Clip>> {
    // One pass is an ordinary clip.
    let take = TrackTake {
        passes: take.passes.filter(|p| p.count > 1),
        ..take.clone()
    };
    let doc = take.session(project)?;
    Ok(doc.tracks.into_iter().flat_map(|t| t.clips).collect())
}
type New = [(usize, Vec<Clip>)];
/// Which of these have every side of their track with them.
fn whole(doc: &Session, new: &New) -> Vec<bool> {
    let spans = |clips: &[Clip]| {
        clips
            .iter()
            .map(|c| (c.start, c.frames))
            .collect::<Vec<_>>()
    };
    let has = |i: usize, own: &[Clip]| new.iter().any(|(t, c)| *t == i && spans(c) == spans(own));
    let whole = |(t, own): &(usize, Vec<Clip>)| doc.linked([*t]).into_iter().all(|i| has(i, own));
    new.iter().map(whole).collect()
}
/// Leave only the latest pass of `length` frames to be placed, and return the
/// earlier ones. A last pass that ended before its middle is given up, unless
/// it is all there is.
fn split(new: &mut New, length: u64) -> Vec<Vec<(usize, Vec<Clip>)>> {
    let mut earlier = Vec::new();
    for (track, clips) in new {
        if clips.len() > 1 && clips.last().is_some_and(|c| c.frames < length.div_ceil(2)) {
            clips.pop();
        }
        let latest = clips.split_off(clips.len().saturating_sub(1));
        for (n, clip) in std::mem::replace(clips, latest).into_iter().enumerate() {
            earlier.resize_with(earlier.len().max(n + 1), Vec::new);
            earlier[n].push((*track, vec![clip]));
        }
    }
    earlier
}
/// Every earlier pass becomes an alternate of its track.
fn shelve(doc: &mut Session, earlier: &[Vec<(usize, Vec<Clip>)>]) -> Result<()> {
    for pass in earlier {
        for (track, _) in pass {
            // One call adds both sides of a pair.
            if doc.linked([*track]).first() == Some(track) {
                doc.add_take(*track, pass)?;
            }
        }
    }
    Ok(())
}
/// Put the new clips in, in place of what they cover.
fn lay(doc: &mut Session, new: &New) -> Result<()> {
    let span = |c: &Clip| c.start..c.start.saturating_add(c.frames);
    // Clear first, as both sides of a stereo pair are cleared together.
    for (track, clips) in new {
        for clip in clips {
            // A locked clip stays, and the take covers it.
            let _ = doc.clear_range(&BTreeSet::from([*track]), span(clip), false);
        }
    }
    let mut tops = Vec::new();
    for (track, clips) in new {
        for clip in clips {
            let own = span(clip);
            let sides = doc.linked([*track]).into_iter().chain([*track]);
            let under = sides.flat_map(|t| &doc.tracks[t].clips).filter(|c| {
                let other = span(c);
                other.start < own.end && own.start < other.end
            });
            let top = under.map(|c| c.props.layer).max();
            let above = top.map_or(Some(0), |t| t.checked_add(1));
            tops.push(above.ok_or("no layer is left above a locked clip")?);
        }
    }
    let new = new
        .iter()
        .flat_map(|(t, clips)| clips.iter().map(move |c| (*t, c)));
    for ((track, clip), top) in new.zip(tops) {
        let mut clip = clip.clone();
        clip.props.layer = top;
        doc.tracks[track].clips.push(clip);
    }
    Ok(())
}
/// The key that gives up a running take.
pub(super) fn cancel_key(i: &mut egui::InputState) -> bool {
    use egui::{Key, KeyboardShortcut, Modifiers};
    i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::Period))
}
/// The keys that record at once, and stop a running take.
pub(super) fn record_key(i: &mut egui::InputState) -> bool {
    use egui::{Key, KeyboardShortcut, Modifiers};
    [
        (Modifiers::NONE, Key::F12),
        (Modifiers::COMMAND, Key::Space),
    ]
    .into_iter()
    .any(|(held, key)| i.consume_shortcut(&KeyboardShortcut::new(held, key)))
}

type Opened = (Multitrack, Option<Playback>, Arc<Control>);
impl Studio {
    /// The Record button of the transport.
    pub(super) fn press_record(&mut self) -> Result<()> {
        if let Some(live) = &mut self.tape.live {
            live.stop();
        } else if self.doc.is_none() {
            return self.begin_take(None);
        } else if !self.tape.ready && self.playback.is_some() && !self.paused {
            return Err("stop playback before recording".into());
        } else {
            self.tape.ready ^= true;
        }
        Ok(())
    }
    /// Record now, at the selection or from the cursor on.
    pub(super) fn record(&mut self) -> Result<()> {
        let setup = (
            self.io.input.clone(),
            self.io.output.clone(),
            self.io.block,
            self.io.output_pick,
        );
        self.record_with(|(armed, also), player, start, passes| {
            let setup = audio_io::Setup {
                input: setup.0,
                output: setup.1,
                block: setup.2,
                output_pick: setup.3,
                ..Default::default()
            };
            let (take, playback) = Multitrack::overdub(armed, also, player, start, &setup, passes)?;
            let ctrl = playback.ctrl.clone();
            Ok((take, Some(playback), ctrl))
        })
    }
    fn record_with(
        &mut self,
        open: impl FnOnce(Asked, Player, u64, Option<Passes>) -> Result<Opened>,
    ) -> Result<()> {
        self.tape.ready = false;
        if self.recording.is_some() || self.tape.live.is_some() {
            return Err("a recording is already running".into());
        }
        if self.drafting() {
            return Err("close the open editor before recording".into());
        }
        self.commit_pending_mix();
        let doc = self.doc.clone().ok_or("open a session")?;
        let range = self.span.as_ref().map(tools::Span::range);
        let range = range.filter(|r| !r.is_empty());
        let start = range.as_ref().map_or(self.cursor, |r| r.start);
        let looped = self.tape.mode == Mode::Loop;
        let second = u64::from(doc.sample_rate);
        if looped && range.as_ref().is_none_or(|r| r.end - r.start < second) {
            return Err("select at least one second to loop record".into());
        }
        let armed = self.armed(&doc)?;
        let wide = armed.iter().any(|a| matches!(a.inputs, Inputs::Stereo(..)));
        let passes = range.clone().map(|r| match (looped, r.end - r.start) {
            (true, frames) => Passes::endless(frames, 1 + u16::from(wide), 60 * second),
            (false, frames) => Passes { frames, count: 1 },
        });
        // The new take is heard in place of what the tracks hold there.
        let tracks = armed.iter().map(|a| a.track).collect::<BTreeSet<_>>();
        let end = passes.map_or(u64::MAX, |p| start + p.frames);
        let mut rest = backing(&doc, &tracks, start..end)?;
        if looped {
            // The loop may reach past the last clip.
            rest.minimum_frames = Some(rest.minimum_frames.unwrap_or(0).max(end));
        }
        self.end_playback("Stopped");
        self.retiring = None;
        self.ears.close();
        let mut also = hear::all(&doc);
        also.retain(|l| !tracks.contains(&l.track));
        for l in also
            .iter_mut()
            .filter(|l| self.arm.only().contains(&l.track))
        {
            let track = &doc.tracks[l.track];
            l.gains = heard(track, hear::stereo(l), self.solo.hides(l.track, track));
        }
        let mut player = self.player(&rest)?;
        player.set_loop(range.filter(|_| looped))?;
        let (take, playback, ctrl) = open((&armed, &also), player, start, passes)?;
        take.reserve(self.history.reserved(&self.path, &doc));
        let lanes = armed.iter().map(|a| Lane {
            track: a.track,
            stereo: matches!(a.inputs, Inputs::Stereo(..)),
            loud: vec![],
        });
        self.tape.live = Some(Live {
            take: Some(take),
            ctrl,
            lanes: lanes.collect(),
            also,
            told: BTreeSet::new(),
            start,
            at: start,
            rate: doc.sample_rate,
            end: self.end,
            stopping: None,
            cancelled: false,
            pass: 1,
            written: None,
        });
        self.playback = playback;
        self.paused = false;
        self.prepared = self.setup();
        self.cursor = start;
        self.playback_warning.clear();
        self.transport_status = "Recording".into();
        Ok(())
    }
    /// The armed tracks with a new file for each, beside the session.
    fn armed(&self, doc: &Session) -> Result<Vec<Armed>> {
        let tracks = doc.linked((0..doc.tracks.len()).filter(|&i| self.arm.has(i)));
        if tracks.is_empty() {
            return Err("record-enable a track first".into());
        }
        let folder = self
            .path
            .parent()
            .unwrap_or(Path::new(""))
            .join("Audio Files");
        let reserved = self.history.reserved(&self.path, doc);
        let barred = |whole: &Path, path: &Path| {
            let name = path.file_name();
            name.is_some_and(|name| reserved.contains(&whole.join(name)))
        };
        let mut out = Vec::<Armed>::new();
        for i in tracks {
            let track = &doc.tracks[i];
            let input = track
                .input
                .ok_or(format!("choose an input for {}", track.name))?;
            let name = plain(&track.name);
            std::fs::create_dir_all(&folder).map_err(|e| format!("{}: {e}", folder.display()))?;
            let whole = folder.canonicalize().ok();
            let mut paths = (1..100_000).map(|n| folder.join(format!("{name}_{n:02}.wav")));
            let free = |path: &PathBuf| {
                !path.exists()
                    && out.iter().all(|a| a.path != *path)
                    && self.history.verify_take_path(&self.path, doc, path).is_ok()
                    && !whole.as_ref().is_some_and(|w| barred(w, path))
            };
            out.push(Armed {
                track: i,
                inputs: audio_io::Pick {
                    first: input.first,
                    stereo: input.stereo,
                }
                .into(),
                path: paths.find(free).ok_or("no take name left")?,
                monitor: heard(track, input.stereo, self.solo.hides(i, track)),
            });
        }
        Ok(out)
    }
    /// Whether an editor holds a copy of something in the session.
    fn drafting(&self) -> bool {
        self.routes.is_some()
            || self.locations.is_some()
            || self.tempo.is_some()
            || self.gain_editor.is_some()
            || self.roll.is_some()
            || self.synth.is_some()
            || self.inspector.is_some()
            || self.editing.dialog.is_some()
    }
    /// The keys that end a take work ahead of any dialog.
    pub(super) fn stop_keys(&mut self, ctx: &egui::Context) {
        let Some(live) = &mut self.tape.live else {
            return;
        };
        let typing = ctx.wants_keyboard_input();
        let space =
            |i: &mut egui::InputState| i.consume_key(egui::Modifiers::NONE, egui::Key::Space);
        if ctx.input_mut(cancel_key) {
            live.cancel();
        } else if ctx.input_mut(|i| record_key(i) || (!typing && space(i))) {
            live.stop();
        }
    }
    /// Follows the running take and places it once its files are written.
    pub(super) fn poll_live(&mut self, ctx: &egui::Context) {
        if self.tape.live.is_some() && self.drafting() {
            // Its copy would lack the take, and undo it when applied.
            (self.routes, self.locations, self.tempo) = (None, None, None);
            (self.gain_editor, self.roll) = (None, None);
            (self.synth, self.inspector) = (None, None);
            self.editing.dialog = None;
            self.status = format!("Error · {BUSY}");
        }
        let (Some(live), Some(doc)) = (&mut self.tape.live, &self.doc) else {
            return;
        };
        ctx.request_repaint_after(Duration::from_millis(16));
        live.follow(&mut self.meters, doc, &self.solo);
        if let Some(i) = live.hear(&mut self.meters, doc, &self.solo, &self.arm) {
            self.status = hear::missing(&doc.tracks[i], &self.io);
        }
        self.cursor = live.at;
        if self.cursor >= self.end {
            // Room ahead of the take, so that the picture rarely changes scale.
            self.end = self.cursor + 30 * u64::from(live.rate);
        }
        let overdue = |s: Instant| s.elapsed() > Duration::from_secs(1);
        let over = live
            .take
            .as_ref()
            .is_some_and(|t| t.failed() || t.reached_out() || live.stopping.is_some_and(overdue));
        let over = over || live.cancelled;
        if over && let Some(take) = live.take.take() {
            live.stop();
            self.transport_status = "Finishing the take".into();
            let project = self.path.clone();
            let cancelled = live.cancelled;
            live.written = Some(thread::spawn(move || {
                if cancelled {
                    let left = take.cancel().into_iter().map(|e| (0, e));
                    return (vec![], left.collect());
                }
                let done = take.finish();
                let place = |take: TrackTake| {
                    let clips = clips(&take, &project).map_err(|e| e.to_string());
                    (take, clips)
                };
                (done.takes.into_iter().map(place).collect(), done.errors)
            }));
        }
        if live.written.as_ref().is_some_and(|w| w.is_finished()) {
            let live = self.tape.live.take();
            let cancelled = live.as_ref().and_then(|l| l.cancelled.then_some(l.start));
            if let Some(written) = live.and_then(|l| {
                self.end = l.end;
                l.written
            }) {
                self.status = match written.join() {
                    Ok((_, left)) if cancelled.is_some() => match left.is_empty() {
                        true => "Recording canceled".into(),
                        false => {
                            let left = left.into_iter().map(|e| e.1).collect::<Vec<_>>();
                            format!("Error · recording canceled · {}", left.join(" · "))
                        }
                    },
                    Ok(written) => self.place_live(written),
                    Err(_) => {
                        "Error · the take could not be finished. Its audio is in Audio Files".into()
                    }
                };
            }
            self.end_playback("Stopped");
            self.cursor = cancelled.unwrap_or(self.cursor).min(self.end);
        }
    }
    /// Says what became of the take. No audio is given up here.
    fn place_live(&mut self, (takes, errors): Written) -> String {
        let mut trouble = errors.into_iter().map(|e| e.1).collect::<Vec<_>>();
        let mut kept = Vec::new();
        let mut new = Vec::new();
        let mut lost = Vec::new();
        for (take, clips) in takes {
            match clips {
                Ok(clips) => {
                    new.push((take.track, clips));
                    kept.push(take);
                }
                Err(e) => {
                    trouble.push(e);
                    lost.push(take);
                }
            }
        }
        if let Some(before) = self.doc.clone() {
            let whole = whole(&before, &new);
            if whole.contains(&false) {
                trouble.push("a stereo pair came back without its other side".into());
            }
            let mut stays = whole.iter();
            new.retain(|_| stays.next() == Some(&true));
            let mut stays = whole.iter();
            lost.extend(kept.extract_if(.., |_| stays.next() == Some(&false)));
            if !new.is_empty() {
                self.commit_pending_mix();
                let mut next = before.clone();
                let whole = kept.first().and_then(|t| t.passes).map_or(0, |p| p.frames);
                let earlier = split(&mut new, whole);
                let placed = lay(&mut next, &new)
                    .and_then(|()| shelve(&mut next, &earlier))
                    .and_then(|()| self.refresh(next, self.path.clone(), self.pool.clone()));
                match placed {
                    Ok(()) => self.history.record(before),
                    Err(e) => {
                        trouble.push(e.to_string());
                        lost.append(&mut kept);
                    }
                }
            }
        }
        trouble.extend(lost.iter().map(|take| match take.recover() {
            Ok(path) => format!("Open {}", path.display()),
            Err(e) => {
                let at = take.placements(u64::MAX).first().copied();
                let at = at.map_or(String::new(), |at| {
                    let (from, to) = (at.offset, at.start);
                    format!(
                        ". Its frame {from} belongs at frame {to}, {}",
                        clock(to, take.rate)
                    )
                });
                format!("{e}. Audio kept at {}{at}", take.path.display())
            }
        }));
        let mut notes = Vec::new();
        for take in &kept {
            if take.partial {
                notes.push("the take was cut short");
            }
            notes.push(&take.notices);
        }
        notes.retain(|n| !n.is_empty());
        notes.dedup();
        let count = kept.len();
        let what = format!(
            "Recorded {count} track{}",
            if count == 1 { "" } else { "s" }
        );
        let lines = [notes.join(" · "), trouble.join(" · ")];
        let lines = lines.iter().filter(|l| !l.is_empty());
        let told = lines.fold(what, |all, line| format!("{all} · {line}"));
        match trouble.is_empty() {
            true => told,
            false => format!("Error · {told}"),
        }
    }
}

#[cfg(test)]
#[path = "live_tests.rs"]
mod tests;
