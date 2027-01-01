//! Controllers without a protocol of their own: the user says what a control does and then
//! moves it. The page of the Peripherals window for that, and what is kept of it.
use super::*;
use brotools_surface::{Action, Control, Kind, Learn, Mode};

const NAME: &str = "My own controller";
/// A control that has sent nothing for this long is done moving, and after the longest
/// time it is in any case.
const STILL: Duration = Duration::from_millis(400);
const LONGEST: Duration = Duration::from_secs(5);
/// So many moves tell a knob or a fader from a touch.
const MOVES: usize = 3;
const MOST_STRIPS: u8 = 16;

type Part = (&'static str, fn(u8) -> Action);
const LOST: &str = "The port was lost or sent too much. Move it again.";
/// What a strip can have.
const PARTS: [Part; 6] = [
    ("Fader", Action::Fader),
    ("Knob", Action::Pan),
    ("Mute", Action::Mute),
    ("Solo", Action::Solo),
    ("Record Enable", Action::Arm),
    ("Select", Action::Select),
];
/// What there is once.
const OTHERS: [(&str, Action); 13] = [
    ("Play", Action::Button(Button::Play)),
    ("Stop", Action::Button(Button::Stop)),
    ("Record", Action::Button(Button::Record)),
    ("Rewind", Action::Button(Button::Rewind)),
    ("Fast Forward", Action::Button(Button::Forward)),
    ("Loop", Action::Button(Button::Loop)),
    ("Return to Zero", Action::Button(Button::ToStart)),
    ("Go to End", Action::Button(Button::ToEnd)),
    ("Bank Left", Action::Button(Button::BankLeft)),
    ("Bank Right", Action::Button(Button::BankRight)),
    ("Channel Left", Action::Button(Button::ChannelLeft)),
    ("Channel Right", Action::Button(Button::ChannelRight)),
    ("Cursor Wheel", Action::Jog),
];

/// All that is known, and last one that has still to be taught.
pub(super) fn profiles() -> Vec<Profile> {
    let mut all = built_in();
    let mut own = Profile::learned(NAME, 8);
    own.note = "For a controller without Mackie Control or HUI. Choose its ports and connect it, \
                then teach it what each control does."
        .into();
    all.push(own);
    all
}
/// Takes a profile file in place of the empty one.
pub(super) fn import(
    ui: &mut egui::Ui,
    profiles: &mut [Profile],
) -> std::result::Result<(), String> {
    if !ui.button("Import…").clicked() {
        return Ok(());
    }
    let files = FileDialog::new()
        .set_title("Import a controller")
        .add_filter("Controller", &["toml"]);
    if let (Some(path), Some(last)) = (files.pick_file(), profiles.last_mut()) {
        *last = read(&path)?;
    }
    Ok(())
}
fn read(path: &Path) -> std::result::Result<Profile, String> {
    let profile = Profile::load(path)?;
    teachable(profile).map_err(|e| format!("{}: {e}", path.display()))
}
/// The one check of what comes from a file, from the settings, or to the page.
fn teachable(profile: Profile) -> std::result::Result<Profile, String> {
    if profile.protocol != Protocol::Midi || profile.units != 1 {
        return Err("this is no controller that can be taught".into());
    }
    // It has to fit into a file again.
    profile.to_toml().map(|_| profile)
}
/// The button that teaches a desk, if it is one for that.
pub(super) fn offer(ui: &mut egui::Ui, n: usize, desk: &Desk, lesson: &mut Option<Lesson>) {
    if desk.own.is_some() {
        let may = desk.worker.is_ok();
        if ui.add_enabled(may, egui::Button::new("Teach…")).clicked() {
            *lesson = Lesson::new(n, desk);
        }
    }
}
impl Desk {
    pub(super) fn taught(
        name: String,
        own: String,
        pairs: Vec<Pair>,
        others: &[Desk],
        ctx: &egui::Context,
    ) -> Self {
        let profile = Profile::parse(&own).and_then(teachable);
        let named = profile.as_ref().map(|p| p.name_ports(&pairs));
        let (pairs, wrong) = match named {
            Ok(Ok(named)) => (named, None),
            Ok(Err(e)) => (pairs, Some(e)),
            Err(_) => (pairs, None),
        };
        let way = profile.as_ref().map_or(Way::Midi, Way::of);
        let wrong = wrong.or_else(|| clash(&pairs, others, way));
        let worker = match (wrong, profile) {
            (Some(e), _) => Err(e),
            (None, Err(e)) => {
                let first = e.lines().next().unwrap_or_default();
                Err(format!("What it was taught is damaged: {first}"))
            }
            (None, Ok(profile)) => begin(profile, &pairs, ctx).map_err(|e| e.to_string()),
        };
        Self {
            profile: name,
            way,
            own: Some(own),
            hui: false,
            main: 0,
            pairs,
            worker,
        }
    }
}

/// The message of a control in words.
fn told(c: &Control) -> String {
    let (n, channel) = (c.number, c.channel);
    match c.kind {
        Kind::Note => format!("Note {n}, channel {channel}"),
        Kind::Cc => format!("CC {n}, channel {channel}"),
        Kind::Cc14 => format!("CC {n} and {}, channel {channel}", n + 32),
        Kind::Pitch => format!("Pitch bend, channel {channel}"),
    }
}
fn called(does: Action) -> String {
    let one = OTHERS.iter().find(|o| o.1 == does);
    let strip = |n: u8| PARTS.iter().find(|p| p.1(n) == does).map(|p| (p.0, n));
    let strip = (1..=u8::MAX).find_map(strip);
    match (one, strip, does) {
        (Some((name, _)), ..) => (*name).into(),
        (_, Some((name, n)), _) => format!("{name} {n}"),
        (.., Action::Turn(n)) => format!("Knob {n}"),
        _ => "another control".into(),
    }
}
/// What a button does, also one that cannot be taught here.
fn named(button: Button) -> String {
    let known = OTHERS.iter().find(|o| o.1 == Action::Button(button));
    match (button, known) {
        (Button::Nothing, _) => "switched off".into(),
        (_, Some((name, _))) => (*name).into(),
        _ => {
            let mut words = String::new();
            for c in format!("{button:?}").chars() {
                if c.is_uppercase() && !words.is_empty() {
                    words.push(' ');
                }
                words.push(c);
            }
            words
        }
    }
}
/// The ways a control like this can be read.
fn ways(c: &Control) -> &'static [(Mode, &'static str)] {
    const KNOB: [(Mode, &str); 4] = [
        (Mode::Absolute, "With ends"),
        (Mode::Offset, "Endless, around 64"),
        (Mode::SignBit, "Endless, 1 and 65"),
        (Mode::TwosComplement, "Endless, 1 and 127"),
    ];
    const BUTTON: [(Mode, &str); 2] = [
        (Mode::Absolute, "Sends on and off"),
        (Mode::Latch, "Sends once for each press"),
    ];
    match c.does {
        _ if c.kind != Kind::Cc => &[],
        Action::Pan(_) | Action::Turn(_) => &KNOB,
        Action::Jog => &KNOB[1..],
        Action::Fader(_) | Action::Master | Action::Touch(_) | Action::TouchMaster => &[],
        _ => &BUTTON,
    }
}
/// A knob is another control when it has no ends.
fn turned(mut c: Control, mode: Mode) -> Control {
    c.mode = mode;
    c.does = match (c.does, mode) {
        (Action::Pan(n) | Action::Turn(n), Mode::Absolute) => Action::Pan(n),
        (Action::Pan(n) | Action::Turn(n), _) => Action::Turn(n),
        (does, _) => does,
    };
    c
}

/// A controller is being taught. Until this ends it controls nothing.
pub(super) struct Lesson {
    desk: usize,
    board: Arc<Mutex<Board>>,
    /// What it goes on with.
    kept: Profile,
    draft: Profile,
    /// What was chosen, and whether it waits for a control to be moved.
    chosen: Option<Action>,
    waits: bool,
    learn: Learn,
    /// Since when it waits, or the control moves that it is.
    since: Instant,
    /// The control of this gesture, how often it has moved, and when it did last.
    found: Option<(Control, usize, Instant)>,
    /// Nobody knows yet how this one counts.
    asks: Option<Control>,
    /// Said that it still waits.
    warned: bool,
    said: String,
}
impl Drop for Lesson {
    fn drop(&mut self) {
        let mut board = open(&self.board);
        board.turn += 1;
        (board.gesture, board.bytes) = (0, None);
        board.fresh = Some(self.kept.clone());
    }
}
impl Lesson {
    pub fn new(desk: usize, of: &Desk) -> Option<Self> {
        let kept = teachable(Profile::parse(of.own.as_ref()?).ok()?).ok()?;
        let board = of.worker.as_ref().ok()?.board.clone();
        open(&board).turn += 1;
        Some(Self {
            desk,
            board,
            draft: kept.clone(),
            kept,
            chosen: None,
            waits: false,
            learn: Learn::default(),
            since: Instant::now(),
            found: None,
            asks: None,
            warned: false,
            said: String::new(),
        })
    }
    /// What does this now. A knob can be there with ends or without.
    fn at(&self, does: Action) -> Option<&Control> {
        let same = |c: &&Control| turned(**c, Mode::Absolute).does == does;
        self.draft.controls.iter().find(same)
    }
    fn clear(&mut self, does: Action) {
        let same = |c: &Control| turned(*c, Mode::Absolute).does == does;
        self.draft.controls.retain(|c| !same(c));
    }
    fn choose(&mut self, does: Action) {
        self.chosen = Some(does);
        self.said.clear();
        self.begin();
    }
    /// A new gesture. Nothing of the one before counts.
    fn begin(&mut self) {
        self.stop();
        (self.waits, self.since) = (true, Instant::now());
        // Each has a number of its own, in every lesson.
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let mut board = open(&self.board);
        (board.gesture, board.bytes) = (NEXT.fetch_add(1, Relaxed), Some(vec![]));
    }
    /// Whether the port listens for this gesture by now.
    fn is_ready(&self) -> bool {
        let board = open(&self.board);
        board.taken == board.gesture
    }
    fn stop(&mut self) {
        (self.waits, self.warned) = (false, false);
        (self.found, self.asks, self.learn) = (None, None, Learn::default());
        let mut board = open(&self.board);
        (board.gesture, board.bytes) = (0, None);
    }
    /// The control that moves for the chosen one.
    fn moving(&self) -> Option<Control> {
        let does = self.chosen?;
        let knob = matches!(does, Action::Pan(_) | Action::Jog);
        let like = if knob { Action::Pan(1) } else { does };
        let found = self.learn.finish(like, Mode::Absolute)?;
        let least = match knob || matches!(does, Action::Fader(_)) {
            true => MOVES,
            false => 1,
        };
        let fits = does != Action::Jog || found.kind == Kind::Cc;
        let found = Control { does, ..found };
        (fits && self.learn.moves(&found) >= least).then_some(found)
    }
    fn teach(&mut self, control: Control) {
        let does = turned(control, Mode::Absolute).does;
        self.clear(does);
        let before = self.draft.controls.clone();
        self.draft.teach(control);
        let lost = before.iter().find(|c| !self.draft.controls.contains(c));
        self.said = lost.map_or(String::new(), |c| {
            format!("{} had this before, and has nothing now.", called(c.does))
        });
    }
    /// Takes what has come. The first control that moves enough is the one, and is known
    /// once it rests, whatever else sends.
    fn hear(&mut self) {
        if !self.waits {
            return;
        }
        let bytes = {
            let mut board = open(&self.board);
            board.bytes.replace(vec![])
        };
        let Some(bytes) = bytes else {
            self.begin();
            self.said = LOST.into();
            return;
        };
        let now = Instant::now();
        for b in bytes {
            self.learn.feed(&[b]);
            if self.found.is_none()
                && let Some(first) = self.moving()
            {
                (self.found, self.since) = (Some((first, 0, now)), now);
            }
        }
        // Its other half can come later, and belongs to it. Nothing else does.
        if let Some((control, ..)) = &mut self.found
            && matches!(control.does, Action::Fader(_) | Action::Pan(_))
            && control.kind == Kind::Cc
            && control.number < 64
        {
            let number = control.number ^ 32;
            if self.learn.moves(&Control { number, ..*control }) > 0 {
                (control.kind, control.number) = (Kind::Cc14, number & 31);
            }
        }
        let over = self.since.elapsed() >= LONGEST;
        match &mut self.found {
            Some((control, moves, last)) => {
                let count = self.learn.moves(control);
                if std::mem::replace(moves, count) != count {
                    *last = now;
                }
                if over || last.elapsed() >= STILL {
                    self.conclude();
                }
            }
            None if over => (self.learn, self.since) = (Learn::default(), now),
            None => {}
        }
    }
    fn conclude(&mut self) {
        let Some((control, ..)) = self.found else {
            return;
        };
        // It can have broken off since it was heard last.
        if open(&self.board).bytes.take().is_none() {
            self.begin();
            self.said = LOST.into();
            return;
        }
        let mode = match control.does {
            Action::Pan(_) => self.learn.guess(&control),
            Action::Jog => self.learn.guess(&control).filter(|m| *m != Mode::Absolute),
            _ => Some(Mode::Absolute),
        };
        self.stop();
        match mode {
            Some(mode) => self.teach(turned(control, mode)),
            None => self.asks = Some(control),
        }
    }
    /// What is there to be kept. None if something still waits, which is said once.
    fn finished(&mut self) -> Option<Profile> {
        self.hear();
        self.conclude();
        if (self.waits || self.asks.is_some()) && !self.warned {
            let name = self.chosen.map(called).unwrap_or_default();
            self.said = match self.waits {
                true => format!("{name} still waits to be moved. Click again to leave it."),
                false => format!("Choose how {name} turns first, or click again to leave it."),
            };
            self.warned = true;
            return None;
        }
        self.stop();
        let mut all = self.draft.clone();
        let count = all.strips.unwrap_or(8);
        let there = |c: &Control| c.strip().is_none_or(|n| n <= count);
        all.controls.retain(there);
        Some(all)
    }
    fn cell(&mut self, ui: &mut egui::Ui, does: Action) {
        let chosen = self.chosen == Some(does);
        let words = match self.at(does) {
            _ if chosen && self.waits && !self.is_ready() => "Wait…".into(),
            _ if chosen && self.waits => "Move it…".into(),
            _ if chosen && self.asks.is_some() => "Choose how…".into(),
            Some(c) => told(c),
            None => "–".into(),
        };
        let name = called(does);
        let button = egui::Button::new(RichText::new(words).size(10.)).selected(chosen);
        let press = ui.add_sized([104., 20.], button);
        press.widget_info(|| {
            egui::WidgetInfo::selected(egui::WidgetType::Button, true, chosen, &name)
        });
        if press.on_hover_text(name).clicked() {
            self.choose(does);
        }
    }
    fn strips(&mut self, ui: &mut egui::Ui) {
        let count = self.draft.strips.unwrap_or(8);
        let high = (ui.ctx().content_rect().height() - 420.).clamp(120., 240.);
        egui::ScrollArea::vertical()
            .max_height(high)
            .show(ui, |ui| {
                egui::Grid::new("strips to teach").show(ui, |ui| {
                    ui.label("");
                    for (name, _) in PARTS {
                        ui.label(name);
                    }
                    ui.end_row();
                    for n in 1..=count {
                        ui.label(n.to_string());
                        for (_, does) in PARTS {
                            self.cell(ui, does(n));
                        }
                        ui.end_row();
                    }
                });
            });
    }
    /// The chosen control: what it sends, how that is read, and how to be rid of it.
    fn details(&mut self, ui: &mut egui::Ui) {
        let Some(does) = self.chosen else {
            ui.label("Click what you want to teach, then move that control.");
            return;
        };
        ui.horizontal(|ui| {
            ui.strong(called(does));
            if self.waits {
                ui.label(match does {
                    _ if !self.is_ready() => "Wait for the port.",
                    Action::Pan(_) | Action::Jog => "Turn it to the right and back, then let go.",
                    Action::Fader(_) => "Move it up and down, then let go.",
                    _ => "Press it once.",
                });
                if let Some(last) = self.learn.last() {
                    ui.weak(told(&last));
                }
            }
        });
        ui.horizontal(|ui| {
            if let Some(own) = self.asks {
                ui.label(format!("{}. How does it turn?", told(&own)));
                if let Some(mode) = choose_way(ui, 0, &own, "Choose…") {
                    self.stop();
                    self.teach(turned(own, mode));
                }
            }
        });
        // There can be several from a file.
        let same = |c: &Control| turned(*c, Mode::Absolute).does == does;
        for n in 0..self.draft.controls.len() {
            let Some(own) = self.draft.controls.get(n).copied().filter(same) else {
                continue;
            };
            ui.horizontal(|ui| {
                ui.label(told(&own));
                let now = ways(&own).iter().find(|w| w.0 == own.mode);
                let now = now.map_or("", |w| w.1);
                if let Some(mode) = choose_way(ui, n + 1, &own, now) {
                    self.stop();
                    self.draft.controls[n] = turned(own, mode);
                }
                if ui.button("Clear").clicked() {
                    self.stop();
                    self.draft.controls.remove(n);
                }
            });
        }
        if let Action::Button(button) = does
            && let Some(other) = self.draft.remap.get(&button).filter(|b| **b != button)
        {
            let other = named(*other);
            ui.weak(format!(
                "By the file it came from, this is {other}. Clear All ends that."
            ));
        }
    }
    fn export(&self, all: &Profile) -> Result<()> {
        let text = all.to_toml()?;
        let mut name = format!("{}.toml", all.name.replace(['/', '\\', ':'], "_"));
        let mut folder = None::<PathBuf>;
        loop {
            let mut files = FileDialog::new()
                .set_title("Export this controller")
                .add_filter("Controller", &["toml"])
                .set_file_name(&name);
            if let Some(folder) = &folder {
                files = files.set_directory(folder);
            }
            let Some(path) = files.save_file() else {
                return Ok(());
            };
            let ends = path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("toml"));
            if ends {
                return write(&path, text.as_bytes());
            }
            // The question about replacing was about another name, so it is asked again.
            let mut whole = path.clone().into_os_string();
            whole.push(".toml");
            let whole = PathBuf::from(whole);
            if !whole.try_exists()? {
                return write(&whole, text.as_bytes());
            }
            name = whole
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            folder = whole.parent().map(Path::to_owned);
        }
    }
}
/// The menu of the ways to read a control, if there are several.
fn choose_way(ui: &mut egui::Ui, n: usize, own: &Control, now: &str) -> Option<Mode> {
    let all = ways(own);
    let mut chosen = None;
    if !all.is_empty() {
        egui::ComboBox::from_id_salt(("way", n))
            .width(180.)
            .selected_text(now)
            .show_ui(ui, |ui| {
                for (way, name) in all {
                    if ui.selectable_label(*name == now, *name).clicked() {
                        chosen = Some(*way);
                    }
                }
            });
    }
    chosen
}
impl Surfaces {
    /// The page on which a controller is taught.
    pub(super) fn lesson(&mut self, ui: &mut egui::Ui, panel: &mut Panel) {
        let Some(mut lesson) = panel.lesson.take() else {
            return;
        };
        lesson.hear();
        let (mut done, mut cancel) = (false, false);
        ui.set_width(720.);
        ui.heading("Teach a Controller");
        ui.horizontal(|ui| {
            ui.label("Name");
            let name = egui::TextEdit::singleline(&mut lesson.draft.name).char_limit(60);
            ui.add(name.desired_width(220.));
            ui.label("Strips");
            let mut count = lesson.draft.strips.unwrap_or(8);
            let most = count.max(MOST_STRIPS);
            ui.add(egui::DragValue::new(&mut count).range(1..=most));
            lesson.draft.strips = Some(count);
            // What is beyond goes with Done, so that a count can be corrected.
            let there = |does: &Action| {
                PARTS
                    .iter()
                    .all(|p| (count + 1..=most).all(|n| p.1(n) != *does))
            };
            if lesson.chosen.is_some_and(|does| !there(&does)) {
                lesson.stop();
                lesson.chosen = None;
            }
        });
        ui.label("While this page is open, the controller controls nothing.");
        ui.separator();
        lesson.strips(ui);
        ui.separator();
        egui::Grid::new("buttons to teach").show(ui, |ui| {
            for row in OTHERS.chunks(3) {
                for (name, does) in row {
                    ui.label(*name);
                    lesson.cell(ui, *does);
                }
                ui.end_row();
            }
        });
        ui.separator();
        // Always as high, so that nothing above moves away from a hand.
        let size = vec2(ui.available_width(), 78.);
        let part = ui.allocate_exact_size(size, egui::Sense::hover()).0;
        let mut part = ui.new_child(egui::UiBuilder::new().max_rect(part));
        let all = egui::ScrollArea::vertical().auto_shrink(false);
        all.id_salt("taught").show(&mut part, |ui| {
            lesson.details(ui);
            if !lesson.said.is_empty() {
                ui.colored_label(skin::ORANGE, &lesson.said);
            }
            let worker = self.desks.get(lesson.desk).map(|d| &d.worker);
            if let Some(Ok(worker)) = worker {
                for e in open(&worker.board).errors.iter().flatten() {
                    ui.colored_label(C::LIGHT_RED, e);
                }
            }
        });
        ui.separator();
        ui.horizontal(|ui| {
            done = ui.button("Done").clicked();
            cancel = ui.button("Cancel").clicked();
            if ui.button("Clear All").clicked() {
                lesson.stop();
                lesson.chosen = None;
                lesson.draft.controls.clear();
                lesson.draft.remap.clear();
                lesson.draft.mmc = false;
            }
            if ui.button("Export…").clicked()
                && let Some(all) = lesson.finished()
                && let Err(e) = lesson.export(&all)
            {
                lesson.said = e.to_string();
            }
        });
        if done && let Some(all) = lesson.finished() {
            match all.to_toml() {
                Ok(text) => {
                    self.keep_lesson(&mut lesson, all, text);
                    if let Err(e) = self.save() {
                        panel.error = format!("This setup will not be remembered: {e}");
                    }
                    return;
                }
                Err(e) => lesson.said = e,
            }
        }
        if !cancel {
            panel.lesson = Some(lesson);
        }
    }
    fn keep_lesson(&mut self, lesson: &mut Lesson, all: Profile, text: String) {
        if let Some(desk) = self.desks.get_mut(lesson.desk) {
            (desk.profile, desk.own) = (all.name.clone(), Some(text));
        }
        lesson.kept = all;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use brotools_surface::Port;

    /// A controller in memory. Nothing can be sent to it.
    #[derive(Clone, Default)]
    struct Wire(Arc<Mutex<Vec<u8>>>);
    impl Ports for Wire {
        fn names(&mut self) -> std::result::Result<Names, String> {
            Ok(Names::default())
        }
        fn open(&mut self, _: &Pair) -> std::result::Result<Box<dyn Port>, String> {
            Ok(Box::new(self.clone()))
        }
    }
    impl Port for Wire {
        fn read(&mut self, into: &mut Vec<u8>) -> std::result::Result<(), String> {
            into.append(&mut self.0.lock().unwrap());
            Ok(())
        }
        fn write(&mut self, _: &[u8]) -> std::result::Result<(), String> {
            Ok(())
        }
        fn check(&mut self) -> std::result::Result<(), String> {
            Ok(())
        }
    }
    #[test]
    fn a_controller_that_is_taught_moves_the_mix_afterwards() -> Result<()> {
        let ctx = egui::Context::default();
        let wire = Wire::default();
        let pairs = vec![Pair::default()];
        let empty = Profile::learned("Box", 8);
        let worker = Worker::start(wire.clone(), &empty, pairs.clone(), ctx.clone())?;
        let mut studio = Studio::default();
        studio.add_midi(None)?;
        studio.add_midi(None)?;
        let text = empty.to_toml()?;
        studio.surfaces.desks.push(Desk {
            way: super::Way::Midi,
            profile: "Box".into(),
            own: Some(text),
            hui: false,
            main: 0,
            pairs,
            worker: Ok(worker),
        });
        let send = |studio: &mut Studio, bytes: &[u8]| {
            wire.0.lock().unwrap().extend(bytes);
            for _ in 0..30 {
                std::thread::sleep(Duration::from_millis(5));
                studio.surfaces(&ctx, true);
            }
        };
        let gain = |s: &Studio| s.doc.as_ref().unwrap().tracks[0].gain;
        send(&mut studio, &[]);
        let before = gain(&studio);
        let mut lesson = Lesson::new(0, &studio.surfaces.desks[0]).unwrap();
        let turns = [
            (Action::Fader(1), vec![10, 11, 12, 13], Mode::Absolute),
            (
                Action::Pan(1),
                vec![1, 1, 1, 127, 127],
                Mode::TwosComplement,
            ),
            (Action::Pan(3), vec![1, 1, 65, 65], Mode::SignBit),
            (Action::Pan(4), vec![40, 41, 43, 46], Mode::Absolute),
            (Action::Mute(1), vec![127, 0], Mode::Absolute),
        ];
        for (n, (does, values, mode)) in turns.into_iter().enumerate() {
            lesson.choose(does);
            let number = 20 + n as u8;
            send(&mut studio, &[]);
            let bytes = values.iter().flat_map(|v| [0xb1, number, *v]);
            send(&mut studio, &bytes.collect::<Vec<_>>());
            lesson.hear();
            std::thread::sleep(STILL);
            lesson.hear();
            let own = lesson.at(does).unwrap();
            assert_eq!((own.channel, own.number), (2, number));
            assert_eq!((own.mode, lesson.waits), (mode, false), "{does:?}");
        }
        // Nothing of that was for the mix.
        assert_eq!(gain(&studio), before);
        assert!(!studio.doc.as_ref().unwrap().tracks[0].mute);
        // Small steps around the middle can be of either kind, so that is asked.
        lesson.choose(Action::Pan(2));
        send(&mut studio, &[]);
        send(&mut studio, &[0xb1, 40, 65, 0xb1, 40, 65, 0xb1, 40, 63]);
        assert!(lesson.finished().is_none() && lesson.asks.is_some());
        assert!(lesson.at(Action::Pan(2)).is_none());
        let all = lesson.finished().unwrap();
        let text = all.to_toml()?;
        studio.surfaces.keep_lesson(&mut lesson, all, text.clone());
        drop(lesson);
        // It comes back with the settings, and a damaged file is refused by its name.
        let kept = understood(&studio.surfaces.written());
        assert_eq!(kept[0].3.as_ref(), Some(&text));
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("Box.toml");
        write(&file, text.as_bytes())?;
        assert_eq!(read(&file)?.to_toml()?, text);
        write(&file, &text.as_bytes()[..text.len() / 2])?;
        assert!(read(&file).unwrap_err().contains("Box.toml"));
        send(&mut studio, &[]);
        // The fader does nothing until it meets the level, and then takes it along.
        send(&mut studio, &[0xb1, 20, 1]);
        assert_eq!(gain(&studio), before);
        send(&mut studio, &[0xb1, 20, 127, 0xb1, 20, 30]);
        assert!(gain(&studio) < before && gain(&studio) > 0.);
        send(&mut studio, &[0xb1, 24, 127, 0xb1, 24, 0]);
        assert!(studio.doc.as_ref().unwrap().tracks[0].mute);
        Ok(())
    }
}
