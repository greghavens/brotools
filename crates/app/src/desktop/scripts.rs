//! What scripts can ask for. Each command goes the way of the button or the menu entry
//! for it, on the thread of the window, so it is undone and refused as those are. A
//! script answers no questions: what would ask one is refused.
use super::*;
use brotools_engine::Location;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};
use wire::{Asked, Reply, Server};

pub(super) const NAME: &str = "Answer Scripts on This Computer";
const BUSY: &str = "a dialog is open or a control is held in the window";

#[derive(Default)]
pub(super) struct Scripts {
    server: Option<Server>,
    /// Waits for the end of the one save, bounce or take that it has begun.
    waits: Option<(Wait, Asked)>,
    /// What runs now is for a script alone, so it asks no questions.
    pub quiet: bool,
}
/// What ends later than its command.
#[derive(Clone, Copy, PartialEq)]
enum Wait {
    Save,
    Bounce,
    Take,
    Import,
}
/// How a command ends.
enum Made {
    Now(Value),
    /// Whoever ends what it has begun says how that went.
    Later(Wait),
}
type Line = serde_json::Map<String, Value>;

fn number(line: &Line, name: &str) -> Result<u64> {
    let own = line.get(name).and_then(Value::as_u64);
    own.ok_or_else(|| format!("\"{name}\" has to be a whole number from 0 on").into())
}
fn words<'a>(line: &'a Line, name: &str) -> Result<&'a str> {
    let own = line.get(name).and_then(Value::as_str).map(str::trim);
    let own = own.filter(|w| !w.is_empty());
    own.ok_or_else(|| format!("\"{name}\" has to be a text").into())
}
fn switch(line: &Line) -> Result<bool> {
    let own = line.get("on").and_then(Value::as_bool);
    own.ok_or_else(|| "\"on\" has to be true or false".into())
}
fn file(text: &str) -> Result<PathBuf> {
    let path = PathBuf::from(text);
    match path.is_absolute() {
        true => Ok(path),
        false => Err(format!("{text} has to be a whole path from the root on").into()),
    }
}
fn decibels(gain: f32) -> Value {
    match gain > 0. {
        true => json!((f64::from(20. * gain.log10()) * 100.).round() / 100.),
        false => Value::Null,
    }
}

fn path_text(path: &Path) -> Result<&str> {
    let own = path.to_str();
    own.ok_or_else(|| format!("the path {} is no plain text", path.display()).into())
}

/// Sends lines to the Bro Tools that runs, and prints what it answers.
pub(crate) fn send(lines: impl Iterator<Item = Result<String>>) -> Result<()> {
    wire::talk(&wire::place()?, lines, |answer| println!("{answer}"))
}

impl Studio {
    /// Opens or closes the socket, as the preference says.
    pub(super) fn follow_scripts(&mut self, ctx: &egui::Context) {
        if self.preferences.scripts == self.scripts.server.is_some() {
            return;
        }
        if !self.preferences.scripts {
            self.scripts = Scripts::default();
            return;
        }
        let ctx = ctx.clone();
        let made = wire::place().and_then(|at| Server::open(&at, move || ctx.request_repaint()));
        match made {
            Ok(server) => self.scripts.server = Some(server),
            Err(e) => self.status = format!("Error · scripts are not answered: {e}"),
        }
    }
    /// Does what scripts have asked for since the last frame.
    pub(super) fn answer_scripts(&mut self) {
        while let Some(asked) = self.scripts.server.as_ref().and_then(Server::next) {
            if !asked.take() {
                continue;
            }
            let made = match asked.line.as_object() {
                Some(line) => self.script(line),
                None => Err("a line has to be a JSON object".into()),
            };
            let done = match made {
                Ok(Made::Now(value)) => Ok(value),
                Ok(Made::Later(what)) => {
                    let _ = asked.reply.try_send(Reply::Later);
                    self.scripts.waits = Some((what, asked));
                    continue;
                }
                Err(e) => Err(e.to_string()),
            };
            let _ = asked.reply.try_send(Reply::Done(done));
        }
    }
    /// What a script waited for is over, with this outcome.
    fn answer_waiting(&mut self, what: Wait, done: Result<Value>) {
        if let Some((_, asked)) = self.scripts.waits.take_if(|w| w.0 == what) {
            let done = done.map_err(|e| e.to_string());
            let _ = asked.reply.try_send(Reply::Done(done));
        }
    }
    pub(super) fn end_script(&mut self, saved: std::result::Result<(), String>) {
        let done = saved.map_err(Into::into).map(|()| self.script_session());
        self.answer_waiting(Wait::Save, done);
    }
    pub(super) fn end_script_bounce(&mut self, made: &Result<Option<Vec<PathBuf>>>) {
        let done = match made {
            Err(e) => Err(e.to_string().into()),
            Ok(None) => Err("the bounce was cancelled".into()),
            Ok(Some(files)) => {
                let files = files.iter().map(|f| path_text(f));
                files
                    .collect::<Result<Vec<_>>>()
                    .map(|f| json!({"files": f}))
            }
        };
        self.answer_waiting(Wait::Bounce, done);
    }
    pub(super) fn end_script_import(&mut self, done: Result<()>) {
        let done = done.and_then(|()| self.script_tracks());
        self.answer_waiting(Wait::Import, done);
    }
    /// A take is over. Nobody waits for one that ended by itself.
    pub(super) fn end_script_take(&mut self, said: std::result::Result<String, String>) {
        let done = said.map_err(Into::into).map(|said| {
            let mut now = self.script_transport();
            now["take"] = said.into();
            now
        });
        self.answer_waiting(Wait::Take, done);
    }
    fn script(&mut self, line: &Line) -> Result<Made> {
        let command = words(line, "command")?;
        // These change nothing, so they are answered at any time.
        let known = match command {
            "session" => Some(self.script_session()),
            "tracks" => Some(self.script_tracks()?),
            "transport" => Some(self.script_transport()),
            "selection" => Some(self.script_selection()),
            "locations" => Some(json!(self.opened()?.locations)),
            _ => None,
        };
        if let Some(known) = known {
            return Ok(Made::Now(known));
        }
        let runs = self.playback.is_some() || self.tape.live.is_some() || self.waiting();
        let stops = command == "stop" && (runs || self.recording.is_some());
        if !stops && (self.rendering() || self.recording.is_some()) {
            return Err("wait for the running render or recording".into());
        }
        // Only what plays or records can be stopped at any time.
        if !stops && self.occupied() {
            return Err(BUSY.into());
        }
        let begins = matches!(command, "save" | "bounce") || stops && self.tape.live.is_some();
        if begins && self.scripts.waits.is_some() {
            return Err("a script waits for a save, a bounce or a take already".into());
        }
        if stops && self.recording.is_some() {
            self.finish_take()?;
            return Ok(Made::Now(self.script_transport()));
        }
        if command == "stop" {
            self.run(Action::Stop)?;
            return Ok(match self.tape.live {
                Some(_) => Made::Later(Wait::Take),
                None => Made::Now(self.script_transport()),
            });
        }
        if matches!(command, "open" | "close") {
            if runs
                || self.aside
                || self.collection.is_some()
                || self.hosts.is_asking()
                || self.suites.busy()
                || self.fetching()
                || self.is_exporting()
                || self.editors.printing.is_some()
                || self.scripts.waits.is_some()
            {
                return Err(
                    "stop playback and wait for pending work before changing sessions".into(),
                );
            }
            self.commit_pending_mix();
            self.follow_ride();
            self.settle_owns();
            if self.dirty()
                || self.unsaved
                || self.clip_draft_changed()
                || self.gain_draft_changed()
                || self.routes_changed()
                || self.patch_dirty()
                || self.tempo.is_some()
                || self.notes_changed()
                || self.locations_changed()
                || self.renaming()
                || self.unwritten.is_some()
            {
                return Err("save pending changes before changing sessions".into());
            }
            if command == "open" {
                let p = file(words(line, "file")?)?;
                let extension = p
                    .extension()
                    .and_then(|s| s.to_str())
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                if !matches!(extension.as_str(), "brotools" | "json" | "ptx")
                    || recovery::is_snapshot(&p)
                    || templates::is_template(&p)
                    || !p.is_file()
                {
                    return Err("choose an existing session file".into());
                }
                self.scripts.quiet = true;
                let opened = self.run(Action::Open(p));
                self.scripts.quiet = false;
                opened?;
            } else if self.doc.is_some() {
                self.editing.replaces = true;
                self.take_up(blank(), PathBuf::new(), MediaPool::default())?;
                self.reset_session_windows();
                self.doc = None;
                self.saved = None;
                self.disk = None;
                self.original = None;
                self.left_out.clear();
                self.recovery.clean();
                self.end = 0;
                self.span = None;
                self.status = "Session closed".into();
            }
            return Ok(Made::Now(self.script_session()));
        }
        self.opened()?;
        // What was moved by hand until now is a step of its own.
        self.commit_pending_mix();
        let made = match command {
            "pause" => {
                if self.tape.live.is_some() || self.waiting() {
                    return Err("cannot pause a recording or wait".into());
                }
                if !self.paused && self.playback.is_some() {
                    self.run(Action::Pause)?;
                }
                self.script_transport()
            }
            "play" => {
                if self.playback.is_none() || self.paused {
                    self.run(Action::Play)?;
                    if self.stopped() && !self.waiting() {
                        return Err("playback did not begin".into());
                    }
                }
                self.script_transport()
            }
            "record" => {
                // In a pass for punches this is what the button does there.
                let live = self.tape.live.as_ref();
                if live.is_some_and(|l| l.button() || !l.takes_punches()) {
                    return Err("it is recording already".into());
                }
                self.run(Action::Record)?;
                self.script_transport()
            }
            "locate" => {
                let at = number(line, "at")?;
                self.inside(at)?;
                self.run(Action::Seek(at))?;
                self.script_transport()
            }
            "select" => {
                self.script_select(line)?;
                self.script_selection()
            }
            "new_track" => {
                let name = line.get("name").map(|_| words(line, "name")).transpose()?;
                let kind = line.get("kind").map(|_| words(line, "kind")).transpose()?;
                let stereo = line.get("stereo").and_then(Value::as_bool).unwrap_or(false);
                let kind = kind.unwrap_or("audio");
                let at = self.add_track_of(name, kind, stereo)?;
                self.script_track(at)?
            }
            "rename" => {
                let (i, name) = (self.track_of(line)?, words(line, "name")?.to_owned());
                self.rework("Renamed", |d, _, _| {
                    d.rename_tracks(&BTreeMap::from([(i, name)]))?;
                    Ok(BTreeSet::from([i]))
                })?;
                self.script_track(i)?
            }
            "mute" => {
                let (i, on) = (self.track_of(line)?, switch(line)?);
                if self.riding.mute(self.opened()?, i, self.cursor) != on {
                    let kept = self.press_mutes(on, |d| d.set_mute(i, on))?;
                    self.commit_pending_mix();
                    kept.map_or(Ok(()), Err)?;
                }
                self.script_track(i)?
            }
            "volume" => {
                let i = self.track_of(line)?;
                let gain = match line.get("db") {
                    Some(Value::Null) => 0.,
                    Some(own) => 10f64.powf(own.as_f64().ok_or("\"db\" has to be a number")? / 20.),
                    None => return Err("\"db\" is missing. null is silence.".into()),
                };
                // A hair above 12 dB is what a fader can do.
                if !(0.0..=4.).contains(&gain) {
                    return Err("a fader ends at +12 dB".into());
                }
                let gain = gain as f32;
                if self.riding.fader(self.opened()?, i, self.cursor) != gain {
                    let kept = self.turn_volume(i, gain)?;
                    self.mix();
                    self.commit_pending_mix();
                    kept.map_or(Ok(()), Err)?;
                }
                self.script_track(i)?
            }
            "solo" => {
                let (i, on) = (self.track_of(line)?, switch(line)?);
                if self.solo.has(i) != on
                    && let Some(doc) = &self.doc
                {
                    self.solo.press(doc, i, solo::Press::Toggle);
                    self.mix();
                    if self.solo.has(i) != on {
                        return Err("the solo of this track did not change".into());
                    }
                }
                self.script_track(i)?
            }
            "arm" => {
                let (i, on) = (self.track_of(line)?, switch(line)?);
                if self.arm.ready(i) != on {
                    self.press_arm(i, arm::Press::Record(arm::Reach::One))?;
                    if self.arm.ready(i) != on {
                        return Err("this track cannot be record-enabled as it is".into());
                    }
                }
                self.script_track(i)?
            }
            "import" => {
                let files = line.get("files").and_then(Value::as_array);
                let files = files.filter(|f| !f.is_empty());
                let files = files.ok_or("\"files\" has to be a list of audio files")?;
                let path = |v: &Value| file(v.as_str().ok_or("a file has to be a text")?);
                let files = files.iter().map(path).collect::<Result<Vec<_>>>()?;
                self.run(Action::Import(files, false))?;
                if self.rates.works() {
                    return Ok(Made::Later(Wait::Import));
                }
                self.script_tracks()?
            }
            "save" => {
                let has_file = match &self.original {
                    Some(original) => original.replaceable(),
                    None => self.saved.is_some() && !self.unsaved,
                };
                if !has_file {
                    return Err("choose a name in the window with Save As first".into());
                }
                self.scripts.quiet = true;
                let done = self.run(Action::Save(false));
                self.scripts.quiet = false;
                done?;
                if self.hosts.is_told() {
                    return Ok(Made::Later(Wait::Save));
                }
                self.script_session()
            }
            "export_midi" => {
                let path = file(
                    line.get("file")
                        .and_then(Value::as_str)
                        .ok_or("provide a MIDI file path")?,
                )?;
                if !brotools_session_import::is_midi(&path) {
                    return Err("use .mid or .midi for a MIDI file".into());
                }
                brotools_session_import::export_midi(self.opened()?, &path)?;
                json!({"files":[path_text(&path)?]})
            }
            "bounce" => {
                self.script_bounce(line)?;
                return Ok(Made::Later(Wait::Bounce));
            }
            "add_location" => {
                self.script_location(line)?;
                json!(self.opened()?.locations)
            }
            "go_to_location" => {
                let n = number(line, "number")?;
                let mut all = self.opened()?.locations.iter();
                let own = all.find(|l| u64::from(l.number) == n).cloned();
                let own = own.ok_or("there is no memory location of this number")?;
                self.inside(own.end.unwrap_or(own.start).max(own.start))?;
                self.go_to_location(&own)?;
                self.script_transport()
            }
            "undo" | "redo" => {
                self.note_choice();
                self.catch_up();
                self.landing = None;
                if !self.step(command == "redo")? {
                    return Err(format!("there is nothing to {command}").into());
                }
                self.note_choice();
                self.script_session()
            }
            _ => return Err(format!("there is no command {command:?}").into()),
        };
        Ok(Made::Now(made))
    }
    fn opened(&self) -> Result<&Session> {
        Ok(self.doc.as_ref().ok_or("no session is open")?)
    }
    fn inside(&self, at: u64) -> Result<()> {
        match at <= self.end {
            true => Ok(()),
            false => Err(format!("the session ends at {}", self.end).into()),
        }
    }
    /// The track that a line names, by its number from 1 on or by its name.
    fn track_of(&self, line: &Line) -> Result<usize> {
        self.track_at(line.get("track").ok_or("\"track\" is missing")?)
    }
    fn track_at(&self, own: &Value) -> Result<usize> {
        let doc = self.opened()?;
        let mut found = doc.rows().filter(|&i| match own {
            Value::String(name) => doc.tracks[i].name == *name,
            own => own.as_u64() == Some(i as u64 + 1),
        });
        match (found.next(), found.next()) {
            (Some(i), None) => Ok(i),
            (Some(_), Some(_)) => Err(format!("several tracks are called {own}").into()),
            (None, _) => Err(format!("there is no track {own}").into()),
        }
    }
    fn script_select(&mut self, line: &Line) -> Result<()> {
        let (start, end) = (number(line, "start")?, number(line, "end")?);
        if end < start {
            return Err("a selection cannot end before it starts".into());
        }
        self.inside(end)?;
        let own = line.get("tracks").and_then(Value::as_array);
        let own = own.ok_or("\"tracks\" has to be a list of the first and the last track")?;
        let own = own.iter().map(|t| self.track_at(t));
        let own = own.collect::<Result<BTreeSet<_>>>()?;
        let (first, last) = own.first().zip(own.last()).ok_or("choose a track")?;
        // As a drag with the Selector does it.
        self.paste_target = Some(*first);
        self.board.pick(*first);
        self.editors.edit.let_go();
        self.selection = None;
        self.span = Some(tools::Span::over(*first..=*last, &(start..end)));
        if self.stopped() || self.split.is_some() {
            self.run(Action::Place(start))?;
        }
        Ok(())
    }
    fn script_location(&mut self, line: &Line) -> Result<()> {
        let start = number(line, "at")?;
        let end = line.get("end").map(|_| number(line, "end")).transpose()?;
        let mut all = self.opened()?.locations.clone();
        let free = |n: &u32| all.iter().all(|l| l.number != *n);
        let number = (1..=u32::MAX).find(free).ok_or("no number is left")?;
        let name = match line.get("name") {
            Some(_) => words(line, "name")?.to_owned(),
            None => format!("Marker {number}"),
        };
        all.push(Location {
            number,
            start,
            end,
            name,
            comments: String::new(),
            general: Default::default(),
        });
        Location::validate(&all)?;
        self.commit_locations(all)
    }
    fn script_bounce(&mut self, line: &Line) -> Result<()> {
        // As it was sent, with every blank.
        let text = line.get("file").and_then(Value::as_str);
        let text = text.filter(|t| t.ends_with(".wav"));
        let to = file(text.ok_or("\"file\" has to end in .wav")?)?;
        let name = to.file_name().and_then(|n| n.to_str());
        let name = name.and_then(|n| n.strip_suffix(".wav"));
        let name = name.ok_or("\"file\" has to end in .wav")?;
        // The file gets exactly this name, or none is written.
        if brotools_engine::file_base(name)? != name {
            return Err("a file name cannot begin or end with a blank".into());
        }
        if to.symlink_metadata().is_ok() {
            return Err(format!("{} exists already", to.display()).into());
        }
        let folder = to.parent().filter(|f| f.is_dir());
        let folder = folder.ok_or("the folder of this file does not exist")?;
        let range = if line.contains_key("start") || line.contains_key("end") {
            let bounds = number(line, "start")?..number(line, "end")?;
            if bounds.is_empty() || bounds.end > self.end {
                return Err("choose a nonempty range within the session".into());
            }
            Some(bounds)
        } else {
            None
        };
        let source = if line.contains_key("source") {
            let label = words(line, "source")?;
            let all = self.opened()?.mix_sources();
            let mut matches = all.into_iter().filter(|(_, name)| name == label);
            let (source, _) = matches.next().ok_or("unknown bounce source")?;
            if matches.next().is_some() {
                return Err("ambiguous bounce source".into());
            }
            source
        } else {
            brotools_engine::MixSource::Master
        };
        self.bounce_to(name.to_owned(), folder.to_owned(), source, range)
    }
    fn script_session(&self) -> Value {
        let doc = self.doc.as_ref();
        // A name can hold what no text can. That is told apart from none.
        let path = path_text(&self.path);
        json!({
            "program": concat!("Bro Tools ", env!("CARGO_PKG_VERSION")),
            "open": doc.is_some(),
            "name": self.path.file_stem().unwrap_or_default().to_str(),
            "path": path.as_ref().ok(),
            "path_error": path.as_ref().err().map(ToString::to_string),
            "sample_rate": doc.map(|d| d.sample_rate),
            "end": self.end,
            "tracks": doc.map(|d| d.rows().count()),
            "changed": self.dirty(),
            "undo": self.history.done(),
        })
    }
    fn script_tracks(&self) -> Result<Value> {
        let all = self.opened()?.rows().map(|i| self.script_track(i));
        Ok(Value::Array(all.collect::<Result<_>>()?))
    }
    fn script_track(&self, i: usize) -> Result<Value> {
        let doc = self.opened()?;
        let track = doc.tracks.get(i).ok_or("this track is gone")?;
        Ok(json!({
            "track": i + 1,
            "name": track.name,
            "kind": dialogs::kind_word(track),
            "db": decibels(self.riding.fader(doc, i, self.cursor)),
            "mute": self.riding.mute(doc, i, self.cursor),
            "solo": self.solo.has(i),
            "arm": self.arm.ready(i),
            "clips": track.clips.len(),
        }))
    }
    fn script_transport(&self) -> Value {
        let live = self.tape.live.as_ref();
        let state = match &self.playback {
            _ if self.recording.is_some() || live.is_some_and(live::Live::records_now) => {
                "recording"
            }
            _ if live.is_some() => "playing",
            _ if self.waiting() => "waiting",
            Some(_) if !self.paused => "playing",
            _ if self.paused => "paused",
            _ => "stopped",
        };
        let at = self.playback.as_ref().filter(|_| !self.paused);
        json!({
            "state": state,
            "at": at.map_or(self.cursor, |p| p.ctrl.cursor()),
            "loop": self.cycle.active().map(|r| [r.start, r.end]),
        })
    }
    fn script_selection(&self) -> Value {
        let tracks = match (&self.span, self.selection) {
            (Some(span), _) => Some(span.tracks()),
            (None, clip) => clip.map(|c| c.0..=c.0),
        };
        let range = self.time_range();
        let named = |t: std::ops::RangeInclusive<usize>| [t.start() + 1, t.end() + 1];
        json!({
            "start": range.as_ref().map(|r| r.start),
            "end": range.as_ref().map(|r| r.end),
            "tracks": tracks.filter(|_| range.is_some()).map(named),
        })
    }
}

#[cfg(test)]
#[path = "scripts_tests.rs"]
mod tests;
