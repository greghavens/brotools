//! What scripts can ask for. Each command goes the way of the button or the menu entry
//! for it, on the thread of the window, so it is undone and refused as those are. A
//! script answers no questions: what would ask one is refused.
use super::*;
use brotools_engine::{Location, Track};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use wire::{Asked, Reply, Server};

pub(super) const NAME: &str = "Answer Scripts on This Computer";
const BUSY: &str = "Bro Tools has a dialog open. Close it first.";

/// Something that goes on after its command.
enum Job {
    Save,
    Bounce(PathBuf),
}
#[derive(Default)]
pub(super) struct Scripts {
    server: Option<Server>,
    job: Option<(Job, Asked)>,
}
/// How a command ends.
enum Made {
    Now(Value),
    Later(Job),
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
        self.end_script_job();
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
                Ok(Made::Later(job)) => {
                    let _ = asked.reply.try_send(Reply::Later);
                    self.scripts.job = Some((job, asked));
                    continue;
                }
                Err(e) => Err(e.to_string()),
            };
            let _ = asked.reply.try_send(Reply::Done(done));
        }
    }
    fn end_script_job(&mut self) {
        let goes_on = match &self.scripts.job {
            None => return,
            Some((Job::Save, _)) => self.hosts.is_asking(),
            Some((Job::Bounce(_), _)) => self.rendering(),
        };
        if goes_on {
            return;
        }
        let Some((job, asked)) = self.scripts.job.take() else {
            return;
        };
        let failed = self.status.strip_prefix("Error · ").map(str::to_owned);
        let done = match (failed, job) {
            (Some(why), _) => Err(why),
            (None, Job::Save) => match self.unwritten.take() {
                Some(asked) => Err(asked.says()),
                None => Ok(self.script_session()),
            },
            (None, Job::Bounce(file)) => match file.is_file() {
                true => Ok(json!({"file": file})),
                false => Err("the bounce was cancelled".into()),
            },
        };
        let _ = asked.reply.try_send(Reply::Done(done));
    }
    /// Takes back a question that a command has opened, and refuses with it.
    fn unasked(&mut self) -> std::result::Result<(), String> {
        if let Some(asked) = self.unwritten.take() {
            return Err(asked.says());
        }
        match self.asked() {
            true => Err("this needs an answer in the window".into()),
            false => Ok(()),
        }
    }
    /// Runs a command of the window that says in the status line what went wrong.
    fn watched(&mut self, act: impl FnOnce(&mut Self) -> Result<()>) -> Result<()> {
        let asked = self.asked();
        let old = std::mem::take(&mut self.status);
        let done = act(self);
        if let Err(e) = &done {
            self.status = format!("Error · {e}");
        }
        let failed = self.status.strip_prefix("Error · ").map(str::to_owned);
        if self.status.is_empty() {
            self.status = old;
        }
        done?;
        if !asked {
            self.unasked()?;
        }
        failed.map_or(Ok(()), |why| Err(why.into()))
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
        if command == "stop" {
            self.watched(|s| match s.recording.is_some() {
                true => s.finish_take(),
                false => s.run(Action::Stop),
            })?;
            return Ok(Made::Now(self.script_transport()));
        }
        if self.rendering() || self.recording.is_some() {
            return Err("wait for the running render or recording".into());
        }
        if self.dialog_open() {
            return Err(BUSY.into());
        }
        if self.drag.is_some() || self.turning.is_some() {
            return Err("the mouse is moving something in the window".into());
        }
        self.opened()?;
        let made = match command {
            "play" => {
                if self.playback.is_none() || self.paused {
                    self.watched(|s| s.run(Action::Play))?;
                }
                self.script_transport()
            }
            "record" => {
                if self.tape.live.is_some() {
                    return Err("it is recording already".into());
                }
                self.watched(|s| s.run(Action::Record))?;
                self.script_transport()
            }
            "locate" => {
                let at = number(line, "at")?;
                self.inside(at)?;
                self.watched(|s| s.run(Action::Seek(at)))?;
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
                let mut at = 0;
                self.watched(|s| {
                    at = s.add_track_of(name, kind, stereo)?;
                    Ok(())
                })?;
                self.script_track(at)?
            }
            "rename" => {
                let (i, name) = (self.track_of(line)?, words(line, "name")?.to_owned());
                self.watched(|s| {
                    s.rework("Renamed", |d, _, _| {
                        d.rename_tracks(&BTreeMap::from([(i, name)]))?;
                        Ok(BTreeSet::from([i]))
                    })
                })?;
                self.script_track(i)?
            }
            "mute" => {
                let (i, on) = (self.track_of(line)?, switch(line)?);
                self.script_mix(i, |t| t.mute = on)?;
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
                self.script_mix(i, |t| t.gain = gain as f32)?;
                self.script_track(i)?
            }
            "solo" => {
                let (i, on) = (self.track_of(line)?, switch(line)?);
                if self.solo.has(i) != on {
                    self.watched(|s| {
                        s.answer(i, tracks::Ask::Solo(solo::Press::Toggle));
                        Ok(())
                    })?;
                }
                self.script_track(i)?
            }
            "arm" => {
                let (i, on) = (self.track_of(line)?, switch(line)?);
                if self.arm.ready(i) != on {
                    let press = arm::Press::Record(arm::Reach::One);
                    self.watched(|s| {
                        s.answer(i, tracks::Ask::Arm(press));
                        Ok(())
                    })?;
                }
                self.script_track(i)?
            }
            "import" => {
                let files = line.get("files").and_then(Value::as_array);
                let files = files.filter(|f| !f.is_empty());
                let files = files.ok_or("\"files\" has to be a list of audio files")?;
                let path = |v: &Value| file(v.as_str().ok_or("a file has to be a text")?);
                let files = files.iter().map(path).collect::<Result<Vec<_>>>()?;
                self.watched(|s| s.run(Action::Import(files, false)))?;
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
                self.watched(|s| s.run(Action::Save(false)))?;
                if self.hosts.is_asking() {
                    return Ok(Made::Later(Job::Save));
                }
                self.script_session()
            }
            "bounce" => return self.script_bounce(line).map(Made::Later),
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
                self.watched(|s| {
                    s.recall(&own);
                    Ok(())
                })?;
                self.script_transport()
            }
            "undo" | "redo" => {
                let before = self.history.done();
                self.watched(|s| s.run(Action::Undo(command == "redo")))?;
                if self.history.done() == before {
                    return Err(format!("there is nothing to {command}").into());
                }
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
    /// Moves controls of a strip as the mouse does.
    fn script_mix(&mut self, i: usize, set: impl FnOnce(&mut Track)) -> Result<()> {
        let mut next = self.opened()?.tracks[i].clone();
        set(&mut next);
        self.watched(|s| {
            s.answer(i, tracks::Ask::Mix(Box::new(next)));
            s.commit_pending_mix();
            Ok(())
        })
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
        if self.stopped() {
            self.watched(|s| s.run(Action::Place(start)))?;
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
        });
        Location::validate(&all)?;
        self.watched(|s| s.commit_locations(all))
    }
    fn script_bounce(&mut self, line: &Line) -> Result<Job> {
        let to = file(words(line, "file")?)?;
        let wav = to
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("wav"));
        let name = to.file_stem().and_then(|n| n.to_str()).filter(|_| wav);
        let name = name.ok_or("\"file\" has to end in .wav")?.to_owned();
        if to.symlink_metadata().is_ok() {
            return Err(format!("{} exists already", to.display()).into());
        }
        let folder = to.parent().filter(|f| f.is_dir());
        let folder = folder
            .ok_or("the folder of this file does not exist")?
            .to_owned();
        let whole = to.with_file_name(format!("{name}.wav"));
        // Its progress is on show for as long as it takes, which asks nothing.
        self.status.clear();
        self.bounce_to(name, folder)?;
        Ok(Job::Bounce(whole))
    }
    fn script_session(&self) -> Value {
        let doc = self.doc.as_ref();
        let name = self.path.file_stem().unwrap_or_default();
        json!({
            "program": concat!("Bro Tools ", env!("CARGO_PKG_VERSION")),
            "open": doc.is_some(),
            "name": name.to_string_lossy(),
            "path": self.path,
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
        let state = match &self.playback {
            _ if self.recording.is_some() || self.tape.live.is_some() => "recording",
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
