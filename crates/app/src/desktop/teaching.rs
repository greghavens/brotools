//! Controllers without a protocol of their own: the user says what a control does and then
//! moves it. The page of the Peripherals window for that, and what is kept of it.
use super::*;
use brotools_surface::{Action, Control, Kind, Learn, Mode};

const NAME: &str = "My own controller";
/// A control that has sent nothing for this long is done moving.
const STILL: Duration = Duration::from_millis(400);
/// So many moves tell a knob or a fader from a touch.
const MOVES: usize = 3;
const MOST_STRIPS: u8 = 16;

type Part = (&'static str, fn(u8) -> Action);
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
    match profile.protocol == Protocol::Midi && profile.units == 1 {
        true => Ok(profile),
        false => Err(format!(
            "{}: this is no controller that can be taught",
            path.display()
        )),
    }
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
        let profile = Profile::parse(&own);
        let worker = match (clash(&pairs, others, false), profile) {
            (Some(e), _) => Err(e),
            (None, Err(e)) => {
                let first = e.lines().next().unwrap_or_default();
                Err(format!("What it was taught is damaged: {first}"))
            }
            (None, Ok(profile)) => begin(profile, &pairs, ctx).map_err(|e| e.to_string()),
        };
        Self {
            profile: name,
            own: Some(own),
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
    moved: Instant,
    said: String,
}
impl Drop for Lesson {
    fn drop(&mut self) {
        let mut board = open(&self.board);
        (board.learns, board.fresh) = (false, Some(self.kept.clone()));
        board.bytes.clear();
    }
}
impl Lesson {
    pub fn new(desk: usize, of: &Desk) -> Option<Self> {
        let kept = Profile::parse(of.own.as_ref()?).ok()?;
        let board = of.worker.as_ref().ok()?.board.clone();
        {
            let mut board = open(&board);
            board.learns = true;
            board.bytes.clear();
        }
        Some(Self {
            desk,
            board,
            draft: kept.clone(),
            kept,
            chosen: None,
            waits: false,
            learn: Learn::default(),
            moved: Instant::now(),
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
        (self.chosen, self.waits) = (Some(does), true);
        self.learn = Learn::default();
        self.said.clear();
    }
    /// What was moved for the chosen one, if that is clear.
    fn caught(&self) -> Option<Control> {
        let does = self.chosen?;
        let (found, least) = match does {
            Action::Pan(_) | Action::Jog => {
                let mode = self.learn.guess();
                let knob = self.learn.finish(Action::Pan(1), Mode::Absolute)?;
                (turned(Control { does, ..knob }, mode), MOVES)
            }
            Action::Fader(_) => (self.learn.finish(does, Mode::Absolute)?, MOVES),
            _ => (self.learn.finish(does, Mode::Absolute)?, 1),
        };
        let wheel = does != Action::Jog || found.mode != Mode::Absolute;
        (wheel && self.learn.moves(&found) >= least).then_some(found)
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
    /// Takes what has come. A control is known once it rests.
    fn hear(&mut self) {
        let bytes = std::mem::take(&mut open(&self.board).bytes);
        if !bytes.is_empty() {
            self.learn.feed(&bytes);
            self.moved = Instant::now();
        }
        if self.waits
            && self.moved.elapsed() >= STILL
            && let Some(control) = self.caught()
        {
            self.teach(control);
            self.waits = false;
        }
    }
    fn cell(&mut self, ui: &mut egui::Ui, does: Action) {
        let chosen = self.chosen == Some(does);
        let words = match self.at(does) {
            _ if chosen && self.waits => "Move it…".into(),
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
            let Some(own) = self.at(does).copied() else {
                return;
            };
            ui.label(told(&own));
            let all = ways(&own);
            if let Some((_, now)) = all.iter().find(|w| w.0 == own.mode) {
                let mut mode = own.mode;
                egui::ComboBox::from_id_salt("way")
                    .width(180.)
                    .selected_text(*now)
                    .show_ui(ui, |ui| {
                        for (way, name) in all {
                            ui.selectable_value(&mut mode, *way, *name);
                        }
                    });
                if mode != own.mode {
                    self.teach(turned(own, mode));
                    self.waits = false;
                }
            }
            if ui.button("Clear").clicked() {
                self.clear(does);
                self.waits = false;
            }
        });
    }
    fn export(&self) -> Result<()> {
        let text = self.draft.to_toml()?;
        let name = self.draft.name.replace(['/', '\\', ':'], "_");
        let Some(path) = FileDialog::new()
            .set_title("Export this controller")
            .add_filter("Controller", &["toml"])
            .set_file_name(format!("{name}.toml"))
            .save_file()
        else {
            return Ok(());
        };
        write(&path.with_extension("toml"), text.as_bytes())
    }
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
            if lesson.draft.strips != Some(count) {
                lesson.draft.strips = Some(count);
                let there = |c: &Control| c.strip().is_none_or(|n| n <= count);
                lesson.draft.controls.retain(there);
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
        ui.separator();
        ui.horizontal(|ui| {
            done = ui.button("Done").clicked();
            cancel = ui.button("Cancel").clicked();
            if ui.button("Clear All").clicked() {
                lesson.draft.controls.clear();
                (lesson.chosen, lesson.waits) = (None, false);
            }
            if ui.button("Export…").clicked()
                && let Err(e) = lesson.export()
            {
                lesson.said = e.to_string();
            }
        });
        if done {
            match lesson.draft.to_toml() {
                Ok(text) => {
                    self.keep_lesson(&mut lesson, text);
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
    fn keep_lesson(&mut self, lesson: &mut Lesson, text: String) {
        lesson.kept = lesson.draft.clone();
        if let Some(desk) = self.desks.get_mut(lesson.desk) {
            (desk.profile, desk.own) = (lesson.draft.name.clone(), Some(text));
        }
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
            profile: "Box".into(),
            own: Some(text),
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
            (Action::Pan(2), vec![65, 65, 65, 63, 63], Mode::Offset),
            (Action::Pan(3), vec![1, 1, 65, 65], Mode::SignBit),
            (Action::Pan(4), vec![40, 41, 43, 46], Mode::Absolute),
            (Action::Mute(1), vec![127, 0], Mode::Absolute),
        ];
        for (n, (does, values, mode)) in turns.into_iter().enumerate() {
            lesson.choose(does);
            let number = 20 + n as u8;
            let bytes = values.iter().flat_map(|v| [0xb1, number, *v]);
            send(&mut studio, &bytes.collect::<Vec<_>>());
            lesson.hear();
            lesson.moved -= STILL;
            lesson.hear();
            let own = lesson.at(does).unwrap();
            assert_eq!((own.channel, own.number), (2, number));
            assert_eq!((own.mode, lesson.waits), (mode, false), "{does:?}");
        }
        // Nothing of that was for the mix.
        assert_eq!(gain(&studio), before);
        assert!(!studio.doc.as_ref().unwrap().tracks[0].mute);
        let text = lesson.draft.to_toml()?;
        studio.surfaces.keep_lesson(&mut lesson, text.clone());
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
        // The fader does nothing until it meets the level, and then takes it along.
        send(&mut studio, &[0xb1, 20, 1]);
        assert_eq!(gain(&studio), before);
        send(&mut studio, &[0xb1, 20, 127, 0xb1, 20, 30]);
        assert!(gain(&studio) < before && gain(&studio) > 0.);
        send(&mut studio, &[0xb1, 25, 127, 0xb1, 25, 0]);
        assert!(studio.doc.as_ref().unwrap().tracks[0].mute);
        Ok(())
    }
}
