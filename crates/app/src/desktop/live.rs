//! A take on the armed tracks while the rest of the session plays. Nothing may
//! rebuild the session until the take has its place in it.
use super::*;
use brotools_engine::{Clip, Track};
use multitrack::{Armed, Inputs, Multitrack, TrackTake};
use record::Passes;
use skin::*;
use std::collections::BTreeSet;

pub(super) const BUSY: &str = "stop recording first";
/// The picture of a running take holds this many columns a second.
const COLUMNS: u32 = 20;

#[derive(Default)]
pub(super) struct Tape {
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
/// Clips for one track, or why there are none.
type Placed = (TrackTake, std::result::Result<Vec<Clip>, String>);
type Written = (Vec<Placed>, Vec<(usize, String)>);
pub(super) struct Live {
    /// Gone once the files are being finished.
    take: Option<Multitrack>,
    /// Must outlive the take, so nothing else may end it.
    ctrl: Arc<Control>,
    lanes: Vec<Lane>,
    pub start: u64,
    at: u64,
    rate: u32,
    /// Length of the session before the take.
    end: u64,
    stopping: Option<Instant>,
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
    /// Takes in what was captured since the last call.
    fn follow(&mut self, meters: &mut mix::Meters, doc: &Session, solo: &solo::Solo) {
        let Some(take) = &self.take else { return };
        self.at = take.pass_position().0;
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
            take.monitor(n, gains);
            meters.feed(lane.track, peaks, gains);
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
        p.rect_filled(rect, 1., RED.gamma_multiply(0.55).to_opaque());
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

/// Gains of the left and right input behind the fader, as far as monitoring
/// without the strip's plug-ins can follow it.
fn heard(track: &Track, stereo: bool, hidden: bool) -> [f32; 2] {
    if track.mute || hidden || !track.gain.is_finite() {
        return [0.; 2];
    }
    let [left, right] = track.pan.map_or([[1., 0.], [0., 1.]], |p| p.spread());
    let sides = match (stereo, track.pan) {
        (true, _) => [left[0], right[1]],
        (false, Some(_)) => left,
        (false, None) => [1.; 2],
    };
    let b = track.balance.clamp(-1., 1.);
    [sides[0] * (1. - b).min(1.), sides[1] * (1. + b).min(1.)].map(|g| g * track.gain)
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
/// Put the new clips in, in place of what they cover.
fn lay(doc: &mut Session, new: &[(usize, Vec<Clip>)]) {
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
            tops.push(
                under
                    .map(|c| c.props.layer.saturating_add(1))
                    .max()
                    .unwrap_or(0),
            );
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
        self.record_with(|armed, player, start, passes| {
            let setup = audio_io::Setup {
                input: setup.0,
                output: setup.1,
                block: setup.2,
                output_pick: setup.3,
                ..Default::default()
            };
            let (take, playback) = Multitrack::overdub(armed, player, start, &setup, passes)?;
            let ctrl = playback.ctrl.clone();
            Ok((take, Some(playback), ctrl))
        })
    }
    fn record_with(
        &mut self,
        open: impl FnOnce(&[Armed], Player, u64, Option<Passes>) -> Result<Opened>,
    ) -> Result<()> {
        self.tape.ready = false;
        if self.recording.is_some() || self.tape.live.is_some() {
            return Err("a recording is already running".into());
        }
        self.commit_pending_mix();
        let doc = self.doc.clone().ok_or("open a session")?;
        let range = self.span.as_ref().map(tools::Span::range);
        let range = range.filter(|r| !r.is_empty());
        let start = range.as_ref().map_or(self.cursor, |r| r.start);
        let passes = range.map(|r| Passes {
            frames: r.end - r.start,
            count: 1,
        });
        let armed = self.armed(&doc)?;
        // The new take is heard in place of what the tracks hold there.
        let tracks = armed.iter().map(|a| a.track).collect::<BTreeSet<_>>();
        let end = passes.map_or(u64::MAX, |p| start + p.frames);
        let mut rest = doc.clone();
        rest.allow_locked(|d| d.clear_range(&tracks, start..end, false))?;
        self.end_playback("Stopped");
        self.retiring = None;
        let player = self.player(&rest)?;
        let (take, playback, ctrl) = open(&armed, player, start, passes)?;
        let lanes = armed.iter().map(|a| Lane {
            track: a.track,
            stereo: matches!(a.inputs, Inputs::Stereo(..)),
            loud: vec![],
        });
        self.tape.live = Some(Live {
            take: Some(take),
            ctrl,
            lanes: lanes.collect(),
            start,
            at: start,
            rate: doc.sample_rate,
            end: self.end,
            stopping: None,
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
        let tracks = (0..doc.tracks.len()).filter(|&i| self.arm.has(i));
        let tracks = tracks.collect::<Vec<_>>();
        if tracks.is_empty() {
            return Err("record-enable a track first".into());
        }
        let folder = self
            .path
            .parent()
            .unwrap_or(Path::new(""))
            .join("Audio Files");
        let mut out = Vec::<Armed>::new();
        for i in tracks {
            let track = &doc.tracks[i];
            let input = track
                .input
                .ok_or(format!("choose an input for {}", track.name))?;
            let name = plain(&track.name);
            std::fs::create_dir_all(&folder).map_err(|e| format!("{}: {e}", folder.display()))?;
            let mut paths = (1..100_000).map(|n| folder.join(format!("{name}_{n:02}.wav")));
            let free = |path: &PathBuf| {
                !path.exists()
                    && out.iter().all(|a| a.path != *path)
                    && self.history.verify_take_path(&self.path, doc, path).is_ok()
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
    /// Follows the running take and places it once its files are written.
    pub(super) fn poll_live(&mut self, ctx: &egui::Context) {
        let (Some(live), Some(doc)) = (&mut self.tape.live, &self.doc) else {
            return;
        };
        ctx.request_repaint_after(Duration::from_millis(16));
        live.follow(&mut self.meters, doc, &self.solo);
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
        if over && let Some(take) = live.take.take() {
            live.stop();
            self.transport_status = "Finishing the take".into();
            let project = self.path.clone();
            live.written = Some(thread::spawn(move || {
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
            if let Some(written) = live.and_then(|l| {
                self.end = l.end;
                l.written
            }) {
                self.status = match written.join() {
                    Ok(written) => self.place_live(written),
                    Err(_) => {
                        "Error · the take could not be finished. Its audio is in Audio Files".into()
                    }
                };
            }
            self.end_playback("Stopped");
            self.cursor = self.cursor.min(self.end);
        }
    }
    /// Says what became of the take. No audio is given up here.
    fn place_live(&mut self, (takes, errors): Written) -> String {
        let mut trouble = errors.into_iter().map(|e| e.1).collect::<Vec<_>>();
        let mut new = Vec::new();
        let mut kept = Vec::new();
        for (take, clips) in takes {
            match clips {
                Ok(clips) => {
                    new.push((take.track, clips));
                    kept.push(take);
                }
                Err(e) => trouble.push(format!("{e}. Audio kept at {}", take.path.display())),
            }
        }
        if !new.is_empty()
            && let Some(before) = self.doc.clone()
        {
            self.commit_pending_mix();
            let mut next = before.clone();
            lay(&mut next, &new);
            match self.refresh(next, self.path.clone(), self.pool.clone()) {
                Ok(()) => self.history.record(before),
                Err(e) => {
                    trouble.push(e.to_string());
                    trouble.extend(kept.iter().map(|take| match take.recover() {
                        Ok(path) => format!("Open {}", path.display()),
                        Err(e) => format!("{e}. Audio kept at {}", take.path.display()),
                    }));
                    kept.clear();
                }
            }
        }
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
