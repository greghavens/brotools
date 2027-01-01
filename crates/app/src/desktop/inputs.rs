//! The keyboards that play into Bro Tools, and the MIDI Input Enable window
//! that chooses them.
use super::*;
use brotools_surface::{
    MidiKeys,
    keys::{Found, Keyboards, Status},
};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    sync::mpsc::{Receiver, TryRecvError},
};

const FILE: &str = "keyboards.json";
/// How often the open window looks for new keyboards.
const LOOK: Duration = Duration::from_secs(1);

type Names = std::result::Result<Vec<Found>, String>;
struct Panel {
    names: Vec<Found>,
    on: BTreeSet<String>,
    looked: Instant,
    /// Why there is no list, and why the choice did not work.
    unlisted: String,
    error: String,
    /// OK was clicked, but the choice cannot be saved. The next one uses it
    /// all the same.
    unsaved: bool,
}

#[derive(Default)]
pub(super) struct Inputs {
    keys: Option<Keyboards>,
    pub keyboard: computer_keys::Keyboard,
    pending: Vec<brotools_surface::keys::Message>,
    latest: Option<brotools_surface::keys::Message>,
    held: std::collections::BTreeMap<Arc<str>, [u128; 16]>,
    on: Vec<String>,
    panel: Option<Panel>,
    /// A list that was asked for. One at a time, also if the window closes.
    asked: Option<Receiver<Names>>,
    /// Where the choice is kept.
    file: Option<PathBuf>,
    pub take: keytake::KeyTake,
    pub filter_dialog: Option<input_filter::Filter>,
    /// Leads what is played to the tracks that are heard live.
    pub thru: thru::Thru,
    /// The same for equipment outside.
    pub mouth: midi_out::Mouth,
    /// MIDI Thru was switched off.
    pub thru_off: bool,
    /// Played on no keyboard at all.
    #[cfg(test)]
    pub fake: Vec<brotools_surface::keys::Message>,
}
impl Inputs {
    /// The names of the keyboards that are switched on.
    pub fn on(&self) -> &[String] {
        &self.on
    }
    #[cfg(test)]
    pub fn pretend(&mut self, on: &str) {
        self.on = vec![on.into()];
    }
    #[cfg(test)]
    pub fn unplug(&mut self) {
        self.on.clear();
    }
    pub fn is_open(&self) -> bool {
        self.panel.is_some()
    }
    fn keys(&mut self, ctx: &egui::Context) -> &mut Keyboards {
        let ctx = ctx.clone();
        let (thru, mouth) = (self.thru.clone(), self.mouth.clone());
        let tap = Arc::new(move |port: &Arc<str>, bytes| {
            thru.play(port, bytes);
            mouth.play(port, bytes);
        });
        let new = || Keyboards::tapped(MidiKeys, move || ctx.request_repaint(), tap);
        self.keys.get_or_insert_with(new)
    }
    /// Opens the keyboards chosen before, without those `used` elsewhere now.
    pub fn load(&mut self, ctx: &egui::Context, used: impl Fn(&str) -> bool) {
        self.file = self.file.take().or_else(|| surfaces::settings(FILE).ok());
        let Some(Ok(bytes)) = self.file.as_ref().map(std::fs::read) else {
            return;
        };
        let read = serde_json::from_slice(&bytes).unwrap_or_default();
        let mut on = understood(&read);
        on.retain(|name| !used(name));
        if !on.is_empty() && self.keys(ctx).choose(&on, &[]).is_ok() {
            self.on = on;
        }
        arm::show_boards(ctx, &self.on);
    }
    pub fn open(&mut self, ctx: &egui::Context) {
        // One that is ready may be old by now.
        let waits = |a: &Receiver<Names>| matches!(a.try_recv(), Err(TryRecvError::Empty));
        if !self.asked.as_ref().is_some_and(waits) {
            self.asked = Some(self.keys(ctx).names());
        }
        self.panel = Some(Panel {
            names: vec![],
            on: self.on.iter().cloned().collect(),
            looked: Instant::now(),
            unlisted: String::new(),
            error: String::new(),
            unsaved: false,
        });
    }
    pub fn perform(&mut self, ctx: &egui::Context, free: bool) {
        for bytes in self.keyboard.frame(ctx, free) {
            if let Some(message) =
                brotools_surface::keys::Message::new(computer_keys::PORT, Instant::now(), &bytes)
            {
                self.thru.play(&message.port, Some(bytes));
                self.mouth.play(&message.port, Some(bytes));
                self.pending.push(message);
            }
        }
    }
    pub fn has_keyboard(&self) -> bool {
        self.keyboard.open || !self.on.is_empty()
    }
    /// Takes what was played, so the keyboards never wait for a reader.
    pub fn hear(&mut self) -> Vec<brotools_surface::keys::Message> {
        let played = self.keys.as_ref().map(Keyboards::hear).unwrap_or_default();
        #[cfg(test)]
        let played = [std::mem::take(&mut self.fake), played].concat();
        let mut played = played;
        played.append(&mut self.pending);
        if let Some(last) = played.last() {
            self.latest = Some(last.clone());
        }
        for msg in &played {
            let b = msg.bytes();
            let channel = usize::from(b[0] & 15);
            match b[0] >> 4 {
                9 if b[2] != 0 => {
                    self.held.entry(msg.port.clone()).or_default()[channel] |= 1u128 << b[1]
                }
                8 | 9 | 11 => {
                    if let Some(keys) = self.held.get_mut(&msg.port) {
                        if b[0] >> 4 != 11 {
                            keys[channel] &= !(1u128 << b[1]);
                        } else if matches!(b[1], 120 | 123..=127) {
                            keys[channel] = 0;
                        }
                    }
                }
                _ => {}
            }
        }
        self.held.retain(|port, channels| {
            channels.iter().any(|v| *v != 0)
                && (port.as_ref() == computer_keys::PORT
                    || self
                        .keys
                        .as_ref()
                        .is_none_or(|k| matches!(k.status(port), Some(Status::Open))))
        });
        self.take.hear(&played);
        played
    }
    pub fn pitches<'a>(
        &self,
        tracks: impl Iterator<Item = &'a brotools_engine::Track>,
        flats: bool,
    ) -> String {
        let mut keys = 0u128;
        for track in tracks {
            let input = &track.props.listen;
            for (port, channels) in &self.held {
                if input.port.as_deref().is_some_and(|p| p != port.as_ref()) {
                    continue;
                }
                for (i, notes) in channels.iter().enumerate() {
                    if input.channel.is_none_or(|c| usize::from(c) == i) {
                        keys |= *notes;
                    }
                }
            }
        }
        if keys == 0 {
            return "Waiting…".into();
        }
        let notes = (0u8..128)
            .filter(|n| keys & (1u128 << n) != 0)
            .collect::<Vec<_>>();
        let names = notes
            .iter()
            .map(|n| roll::key_name(*n, flats))
            .collect::<Vec<_>>()
            .join(" ");
        if notes.len() < 3 || brotools_engine::lowest_octave().is_none() {
            return names;
        }
        for &root in &notes {
            let intervals = notes
                .iter()
                .map(|n| (n % 12 + 12 - root % 12) % 12)
                .collect::<BTreeSet<_>>();
            let kind = match intervals.into_iter().collect::<Vec<_>>().as_slice() {
                [0, 4, 7] => "",
                [0, 3, 7] => "m",
                [0, 3, 6] => "dim",
                [0, 4, 8] => "aug",
                [0, 4, 7, 10] => "7",
                [0, 4, 7, 11] => "maj7",
                [0, 3, 7, 10] => "m7",
                [0, 3, 6, 10] => "m7b5",
                [0, 3, 6, 9] => "dim7",
                _ => continue,
            };
            let name = roll::key_name(60 + root % 12, flats);
            let root = name.trim_end_matches(|c: char| c.is_ascii_digit());
            return format!("{root}{kind} · {names}");
        }
        names
    }
    pub fn display(&self) -> Option<(&str, String)> {
        let last = self.latest.as_ref()?;
        let bytes = last.bytes();
        let (channel, a, b) = (
            1 + (bytes[0] & 15),
            bytes[1],
            bytes.get(2).copied().unwrap_or_default(),
        );
        let message = match bytes[0] >> 4 {
            8 => format!("Off {a} · {b}"),
            9 if b == 0 => format!("Off {a} · 0"),
            9 => format!("On {a} · {b}"),
            10 => format!("Key {a} · {b}"),
            11 => format!("CC {a} · {b}"),
            12 => format!("Program {a}"),
            13 => format!("Pressure {a}"),
            14 => format!("Bend {}", i32::from(a) + 128 * i32::from(b) - 8192),
            _ => return None,
        };
        Some((&last.port, format!("Ch {channel}   {message}")))
    }
    fn look(&mut self, panel: &mut Panel, ctx: &egui::Context) {
        match self.asked.as_ref().map(Receiver::try_recv) {
            Some(Ok(Ok(names))) => {
                panel.follow(names, &self.on);
                self.asked = None;
                panel.unlisted.clear();
            }
            Some(Ok(Err(e))) => (panel.unlisted, self.asked) = (e, None),
            Some(Err(TryRecvError::Disconnected)) => self.asked = None,
            Some(Err(TryRecvError::Empty)) => {}
            None if panel.looked.elapsed() >= LOOK => {
                panel.looked = Instant::now();
                self.asked = Some(self.keys(ctx).names());
            }
            None => {}
        }
        ctx.request_repaint_after(Duration::from_millis(250));
    }
    /// Saves a choice and then uses it, or does neither. `anyway` uses it even
    /// if it cannot be saved.
    fn settle(
        &mut self,
        ctx: &egui::Context,
        on: Vec<String>,
        seen: &[Found],
        anyway: bool,
    ) -> Result<()> {
        let file = self.file.clone();
        let mut unsaved = None;
        let save = || match save(file.as_deref(), &on) {
            Err(e) if !anyway => {
                let why = unsaved.insert(e.to_string());
                Err(why.clone())
            }
            _ => Ok(()),
        };
        let chosen = self.keys(ctx).choose_when(&on, seen, save);
        if let Some(why) = unsaved {
            return Err(Unsaved(why).into());
        }
        chosen?;
        self.held
            .retain(|port, _| on.iter().any(|name| name == port.as_ref()));
        self.on = on;
        arm::show_boards(ctx, &self.on);
        Ok(())
    }
}
/// Leaves a file alone that is there and cannot be read.
fn save(file: Option<&Path>, on: &[String]) -> Result<()> {
    let file = file.ok_or("no settings folder")?;
    match std::fs::read(file) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => surfaces::keep(file, &json!(on)),
    }
}
#[derive(Debug)]
struct Unsaved(String);
impl std::fmt::Display for Unsaved {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let why = &self.0;
        write!(
            f,
            "This choice cannot be saved: {why}. Click OK again to use it until you quit"
        )
    }
}
impl std::error::Error for Unsaved {}

impl Panel {
    /// A new list. What was ticked means a port, not its name in the last one.
    fn follow(&mut self, names: Vec<Found>, on: &[String]) {
        let mut ticked = BTreeSet::new();
        for name in std::mem::take(&mut self.on) {
            if on.contains(&name) {
                ticked.insert(name);
                continue;
            }
            let before = self.names.iter().find(|f| f.name == name);
            let now = before.and_then(|b| {
                names
                    .iter()
                    .find(|f| (&f.port, f.since) == (&b.port, b.since))
            });
            match now {
                Some(found) => _ = ticked.insert(found.name.clone()),
                None => self.error = format!("{name} was disconnected and is no longer ticked"),
            }
        }
        (self.on, self.names) = (ticked, names);
    }
}
fn understood(file: &Value) -> Vec<String> {
    let all = file.as_array().into_iter().flatten();
    let names: BTreeSet<_> = all.filter_map(|v| Some(v.as_str()?.to_owned())).collect();
    names
        .into_iter()
        .take(brotools_surface::keys::MOST)
        .collect()
}

impl Studio {
    pub(super) fn input_window(&mut self, ctx: &egui::Context) {
        let Some(mut panel) = self.inputs.panel.take() else {
            return;
        };
        self.inputs.look(&mut panel, ctx);
        let (mut close, mut enter) = ctx.input(|i| {
            let key = |k| i.key_pressed(k);
            (key(egui::Key::Escape), key(egui::Key::Enter))
        });
        let area = egui::Modal::new("midi inputs".into()).show(ctx, |ui| {
            ui.set_width(420.);
            ui.heading("MIDI Input Enable");
            // One that is switched on stays in the list while it is away.
            let all: BTreeSet<_> = panel
                .names
                .iter()
                .map(|f| &f.name)
                .chain(self.inputs.on())
                .cloned()
                .collect();
            egui::ScrollArea::vertical()
                .max_height(320.)
                .show(ui, |ui| {
                    for name in &all {
                        let user = self.surfaces.user(name);
                        let mut on = panel.on.contains(name);
                        ui.horizontal(|ui| {
                            let free = user.is_none() || on;
                            let tick = egui::Checkbox::new(&mut on, name);
                            if ui.add_enabled(free, tick).changed() {
                                match on {
                                    true => panel.on.insert(name.clone()),
                                    false => panel.on.remove(name),
                                };
                            }
                            let keys = self.inputs.keys.as_ref();
                            match (user, keys.and_then(|k| k.status(name))) {
                                (Some(user), _) => _ = ui.weak(format!("Used by {user}")),
                                (_, Some(Status::Open)) => _ = ui.weak("Open"),
                                (_, Some(Status::Lost(why))) => {
                                    _ = ui.colored_label(C::LIGHT_RED, why)
                                }
                                _ => {}
                            }
                        });
                    }
                });
            if all.is_empty() {
                ui.label("No MIDI inputs were found.");
            }
            for error in [&panel.unlisted, &panel.error] {
                if !error.is_empty() {
                    ui.colored_label(C::LIGHT_RED, error);
                }
            }
            ui.separator();
            ui.horizontal(|ui| {
                enter |= ui.button("OK").clicked();
                close |= ui.button("Cancel").clicked();
            });
        });
        drop(area);
        if enter && !close {
            let on = panel.on.iter().cloned().collect();
            match self.inputs.settle(ctx, on, &panel.names, panel.unsaved) {
                Ok(()) => close = true,
                Err(e) => {
                    panel.unsaved = e.is::<Unsaved>();
                    panel.error = e.to_string();
                }
            }
        }
        if !close {
            self.inputs.panel = Some(panel);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use brotools_surface::keys::{Gate, Line, Source, Watch};
    use std::sync::Mutex;

    type Gates = Arc<Mutex<Vec<(String, Gate)>>>;
    struct Fake(Gates);
    struct Cable;
    impl Line for Cable {
        fn watch(&self) -> Watch {
            Box::new(|| Ok(()))
        }
    }
    impl Source for Fake {
        fn names(&self) -> Names {
            Ok(["Desk in", "Lower", "Upper"].map(|n| found(n, n)).to_vec())
        }
        fn expect(&self, _: &[String], _: &[Found]) {}
        fn open(&self, name: &str, gate: Gate) -> std::result::Result<Box<dyn Line>, String> {
            self.0.lock().unwrap().push((name.into(), gate));
            Ok(Box::new(Cable))
        }
    }
    fn found(name: &str, id: &str) -> Found {
        Found {
            name: name.into(),
            port: ("Keys".into(), id.into()),
            since: 1,
            asked: 1,
        }
    }
    struct Rig {
        studio: Studio,
        ctx: egui::Context,
        gates: Gates,
        time: f64,
        folder: tempfile::TempDir,
    }
    impl Rig {
        fn new() -> Self {
            let gates = Gates::default();
            let folder = tempfile::tempdir().unwrap();
            let mut studio = Studio::default();
            studio.inputs.keys = Some(Keyboards::new(Fake(gates.clone()), || {}));
            studio.inputs.file = Some(folder.path().join(FILE));
            Self {
                studio,
                ctx: egui::Context::default(),
                gates,
                time: 0.,
                folder,
            }
        }
        /// Draws the window and gives its texts with their places.
        fn frame(&mut self, events: Vec<egui::Event>) -> Vec<(String, egui::Pos2)> {
            self.time += 0.02;
            let raw = egui::RawInput {
                events,
                time: Some(self.time),
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900., 700.),
                )),
                ..Default::default()
            };
            let out = self
                .ctx
                .clone()
                .run(raw, |ctx| self.studio.input_window(ctx));
            let mut found = vec![];
            for shape in out.shapes {
                if let egui::Shape::Text(t) = shape.shape {
                    let middle = t.pos + t.galley.size() / 2.;
                    found.push((t.galley.text().to_owned(), middle));
                }
            }
            found
        }
        /// Frames until a text is shown and lies still.
        fn see(&mut self, words: &str) -> egui::Pos2 {
            let end = Instant::now() + Duration::from_secs(20);
            let mut before = None;
            loop {
                let shown = self.frame(vec![]);
                let at = shown.iter().find(|(t, _)| t == words).map(|(_, at)| *at);
                if let Some(at) = at.filter(|_| at == before) {
                    return at;
                }
                before = at;
                assert!(Instant::now() < end, "{words} in {shown:?}");
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        fn click(&mut self, words: &str) {
            let pos = self.see(words);
            self.frame(vec![egui::Event::PointerMoved(pos)]);
            for pressed in [true, false] {
                self.frame(vec![egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                }]);
            }
        }
        fn opened(&self) -> Vec<String> {
            let gates = self.gates.lock().unwrap();
            gates.iter().map(|(name, _)| name.clone()).collect()
        }
    }

    #[test]
    fn chosen_keyboards_play_and_are_remembered() {
        let mut rig = Rig::new();
        rig.studio.inputs.open(&rig.ctx.clone());
        rig.click("Upper");
        assert!(rig.opened().is_empty(), "nothing opens before OK");
        rig.click("OK");
        assert!(!rig.studio.inputs.is_open());
        assert_eq!(rig.studio.inputs.on(), ["Upper"]);
        rig.studio.inputs.open(&rig.ctx.clone());
        rig.see("Open");
        assert_eq!(rig.opened(), ["Upper"]);
        rig.gates.lock().unwrap()[0]
            .1
            .arrive(0, Instant::now(), &[0x90, 60, 100]);
        let end = Instant::now() + Duration::from_secs(20);
        let mut heard = vec![];
        while heard.is_empty() {
            assert!(Instant::now() < end);
            heard = rig.studio.inputs.hear();
        }
        assert_eq!(heard[0].bytes(), [0x90, 60, 100]);
        assert_eq!(
            rig.studio.inputs.display(),
            Some(("Upper", "Ch 1   On 60 · 100".into()))
        );
        for (bytes, expected) in [
            (&[0xcf, 7][..], "Ch 16   Program 7"),
            (&[0xe2, 0, 64][..], "Ch 3   Bend 0"),
            (&[0x90, 60, 0][..], "Ch 1   Off 60 · 0"),
        ] {
            rig.studio.inputs.fake.push(
                brotools_surface::keys::Message::new("Upper", Instant::now(), bytes).unwrap(),
            );
            assert_eq!(rig.studio.inputs.hear()[0].bytes(), bytes);
            assert_eq!(
                rig.studio.inputs.display(),
                Some(("Upper", expected.into()))
            );
        }
        // Cancel keeps things as they were.
        rig.click("Lower");
        rig.click("Upper");
        rig.click("Cancel");
        assert_eq!(rig.studio.inputs.on(), ["Upper"]);
        // The next start finds the choice, unless a surface has the port now.
        let file = Some(rig.folder.path().join(FILE));
        for (used, on) in [(false, vec!["Upper"]), (true, vec![])] {
            let mut next = Inputs {
                keys: Some(Keyboards::new(Fake(Gates::default()), || {})),
                file: file.clone(),
                ..Default::default()
            };
            next.load(&rig.ctx, |_| used);
            assert_eq!(next.on(), on);
        }
    }
    #[test]
    fn a_choice_is_saved_before_it_is_used() {
        let mut rig = Rig::new();
        // A file where the folder should be.
        let folder = rig.folder.path().join("settings");
        std::fs::write(&folder, "").unwrap();
        rig.studio.inputs.file = Some(folder.join(FILE));
        let warned = |rig: &mut Rig| {
            let shown = rig.frame(vec![]);
            shown.iter().any(|(t, _)| t.contains("cannot be saved"))
        };
        for cancel in [true, false] {
            rig.studio.inputs.open(&rig.ctx.clone());
            rig.click("Upper");
            rig.click("OK");
            assert!(rig.studio.inputs.on().is_empty() && rig.opened().is_empty());
            // It stays there while lists keep coming.
            let end = Instant::now() + LOOK * 2;
            while Instant::now() < end {
                assert!(warned(&mut rig));
                std::thread::sleep(Duration::from_millis(20));
            }
            rig.click(if cancel { "Cancel" } else { "OK" });
            assert!(!rig.studio.inputs.is_open());
        }
        assert_eq!(rig.studio.inputs.on(), ["Upper"]);
    }
    #[test]
    fn a_choice_that_does_not_work_leaves_the_file_alone() {
        let mut rig = Rig::new();
        let file = rig.studio.inputs.file.clone().unwrap();
        let many: Vec<_> = (0..=brotools_surface::keys::MOST)
            .map(|n| n.to_string())
            .collect();
        let ctx = rig.ctx.clone();
        assert!(
            rig.studio
                .inputs
                .settle(&ctx, many.clone(), &[], false)
                .is_err()
        );
        assert!(!file.exists());
        std::fs::write(&file, "[\"Away\", \"Upper\"]").unwrap();
        assert!(rig.studio.inputs.settle(&ctx, many, &[], false).is_err());
        assert_eq!(std::fs::read(&file).unwrap(), b"[\"Away\", \"Upper\"]");
        assert!(rig.studio.inputs.on().is_empty());
    }
    #[cfg(unix)]
    #[test]
    fn a_file_that_cannot_be_read_is_not_replaced() {
        use std::os::unix::fs::PermissionsExt;
        let mut rig = Rig::new();
        let file = rig.studio.inputs.file.clone().unwrap();
        std::fs::write(&file, "[\"Away\"]").unwrap();
        let mode = |m| std::fs::set_permissions(&file, PermissionsExt::from_mode(m)).unwrap();
        mode(0);
        // The administrator can read everything.
        if std::fs::read(&file).is_ok() {
            return;
        }
        let ctx = rig.ctx.clone();
        let on = vec!["Upper".to_owned()];
        let mut settle = |anyway| rig.studio.inputs.settle(&ctx, on.clone(), &[], anyway);
        assert!(settle(false).unwrap_err().is::<Unsaved>());
        settle(true).unwrap();
        assert_eq!(rig.studio.inputs.on(), ["Upper"]);
        mode(0o600);
        assert_eq!(std::fs::read(&file).unwrap(), b"[\"Away\"]");
    }
    #[test]
    fn a_list_that_hangs_is_asked_for_once() {
        let mut rig = Rig::new();
        let (_hangs, asked) = std::sync::mpsc::channel();
        rig.studio.inputs.asked = Some(asked);
        for _ in 0..3 {
            rig.studio.inputs.open(&rig.ctx.clone());
            rig.studio.inputs.panel.as_mut().unwrap().looked = Instant::now() - LOOK * 2;
            rig.frame(vec![]);
            let waits = rig.studio.inputs.asked.as_ref().unwrap().try_recv();
            assert!(matches!(waits, Err(TryRecvError::Empty)));
            rig.studio.inputs.panel = None;
        }
    }
    #[test]
    fn a_tick_stays_with_its_port() {
        let mut rig = Rig::new();
        rig.studio.inputs.open(&rig.ctx);
        let mut panel = rig.studio.inputs.panel.take().unwrap();
        panel.follow(vec![found("Keys", "1"), found("Keys #2", "2")], &[]);
        panel.on = ["Keys".to_owned()].into();
        // The names have changed places, and later the port is gone.
        let turned = vec![found("Keys", "2"), found("Keys #2", "1")];
        panel.follow(turned, &[]);
        assert_eq!(panel.on, ["Keys #2".to_owned()].into());
        assert!(panel.error.is_empty());
        panel.on.insert("Old".into());
        let new = vec![found("Keys", "2"), found("Keys #2", "3")];
        panel.follow(new, &["Old".into()]);
        assert_eq!(panel.on, ["Old".to_owned()].into(), "it was on already");
        assert!(panel.error.contains("Keys #2 was disconnected"));
    }
    #[test]
    fn a_port_of_a_surface_cannot_be_chosen() {
        let mut rig = Rig::new();
        rig.studio.surfaces.occupy("HUI", "Desk in");
        rig.studio.inputs.open(&rig.ctx.clone());
        rig.see("Used by HUI");
        rig.click("Desk in");
        rig.click("OK");
        assert!(rig.studio.inputs.on().is_empty() && rig.opened().is_empty());
    }
    #[test]
    fn odd_files_choose_nothing() {
        assert!(understood(&json!({"a": 1})).is_empty());
        assert_eq!(understood(&json!(["B", 1, "A", "B"])), ["A", "B"]);
    }
}
