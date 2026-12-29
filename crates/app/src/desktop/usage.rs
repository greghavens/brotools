//! The System Usage window: how much of the computer the session takes.
use super::*;
use skin::*;
use sysinfo::{CpuRefreshKind, MemoryRefreshKind, Pid, ProcessRefreshKind, ProcessesToUpdate};

const WIDTH: f32 = 356.;
const ROW: f32 = 13.;
/// How often the system is asked.
const PACE: Duration = Duration::from_secs(1);
/// How long the highest load stays marked.
const HOLD: Duration = Duration::from_secs(3);

#[derive(Default)]
pub(super) struct Usage {
    pub open: bool,
    load: Load,
    /// Kept while the window is open.
    watch: Option<Watch>,
    folded: [bool; 2],
}
/// Time the audio takes, as a part of the time it has.
#[derive(Default)]
struct Load {
    now: f32,
    heard: Option<Instant>,
    peak: Option<(f32, Instant)>,
}
impl Load {
    /// What is left of a load after a second without a higher one.
    const FALL: f32 = 0.05;
    /// Take up the highest load since the last time, or None without playback.
    fn hear(&mut self, fresh: Option<f32>, at: Instant) {
        let passed = self.heard.replace(at).map_or(Duration::ZERO, |h| at - h);
        let left = self.now * Self::FALL.powf(passed.as_secs_f32());
        self.now = fresh.map_or(0., |f| f.max(left));
        let old = self.peak.filter(|p| at.duration_since(p.1) < HOLD);
        self.peak = match old {
            Some(old) if old.0 > self.now => Some(old),
            _ => Some((self.now, at)),
        };
    }
}
struct Watch {
    system: sysinfo::System,
    pid: Option<Pid>,
    asked: Instant,
    /// Bytes per second read and written.
    disk: f64,
}
impl Watch {
    fn new() -> Self {
        let mut watch = Self {
            system: sysinfo::System::new(),
            pid: sysinfo::get_current_pid().ok(),
            asked: Instant::now(),
            disk: 0.,
        };
        watch.ask();
        // What was read before the window opened is no rate.
        watch.disk = 0.;
        watch
    }
    fn ask(&mut self) {
        let passed = self.asked.elapsed().as_secs_f64().max(0.001);
        self.asked = Instant::now();
        let ram = MemoryRefreshKind::nothing().with_ram();
        self.system.refresh_memory_specifics(ram);
        let cpu = CpuRefreshKind::nothing().with_cpu_usage();
        self.system.refresh_cpu_specifics(cpu);
        if let Some(pid) = self.pid {
            let what = ProcessRefreshKind::nothing()
                .with_memory()
                .with_disk_usage();
            let what = what.without_tasks();
            let one = ProcessesToUpdate::Some(&[pid]);
            self.system.refresh_processes_specifics(one, false, what);
        }
        let disk = self.process().map(|p| p.disk_usage());
        let bytes = disk.map_or(0, |d| d.read_bytes.saturating_add(d.written_bytes));
        self.disk = bytes as f64 / passed;
    }
    fn process(&self) -> Option<&sysinfo::Process> {
        self.system.process(self.pid?)
    }
    /// The part of the installed memory that Bro Tools uses.
    fn memory(&self) -> f32 {
        let used = self.process().map_or(0, |p| p.memory());
        used as f32 / self.system.total_memory().max(1) as f32
    }
}

/// A named meter with its value written behind it.
fn row(ui: &mut egui::Ui, name: &str, level: Option<f32>, peak: Option<f32>, value: &str) {
    let (all, touch) = ui.allocate_exact_size(vec2(WIDTH, ROW), egui::Sense::hover());
    let middle = all.center().y;
    let at = egui::pos2(all.left() + 118., middle);
    text(ui, at, Align2::RIGHT_CENTER, 10., LABEL, name);
    let bar = Rect::from_min_size(all.min + vec2(126., 2.), vec2(135., 10.));
    if let Some(level) = level {
        let p = ui.painter();
        p.rect_filled(bar, 1., WELL);
        let x = |part: f32| bar.left() + bar.width() * part.clamp(0., 1.);
        let full = Rect::from_min_max(bar.min, egui::pos2(x(level), bar.bottom()));
        let ink = if level >= 0.9 { RED } else { NUMBER };
        p.rect_filled(full.shrink2(vec2(0., 1.)), 0., ink);
        if let Some(peak) = peak {
            let ink = if peak >= 0.9 { RED } else { NUMBER };
            p.vline(x(peak), bar.y_range(), Stroke::new(1_f32, ink));
        }
    }
    let at = egui::pos2(all.left() + 269., middle);
    text(ui, at, Align2::LEFT_CENTER, 10., C::WHITE, value);
    touch.widget_info(|| {
        let whole = format!("{name}: {value}");
        egui::WidgetInfo::labeled(egui::WidgetType::Label, true, whole)
    });
}
fn percent(part: f32) -> String {
    format!("{:.0}%", part * 100.)
}
/// The head of a section, which folds it. Returns whether the rows show.
fn section(ui: &mut egui::Ui, name: &str, folded: &mut bool) -> bool {
    let (all, touch) = ui.allocate_exact_size(vec2(WIDTH, 17.), egui::Sense::click());
    touch
        .widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, !*folded, name));
    if touch.clicked() {
        *folded ^= true;
    }
    ui.painter().rect_filled(all, 0., FACE);
    let sign = if *folded { "⏵" } else { "⏷" };
    let at = |x| egui::pos2(all.left() + x, all.center().y);
    text(ui, at(6.), Align2::LEFT_CENTER, 10., HEAD, sign);
    text(ui, at(22.), Align2::LEFT_CENTER, 10., HEAD, name);
    !*folded
}

impl Studio {
    /// Take up what the audio callback measured since the last frame.
    pub(super) fn hear_load(&mut self) {
        let fresh = self.playback.as_ref().map(|p| p.ctrl.load.swap(0, Relaxed));
        let fresh = fresh.map(|f| f as f32 / 1000.);
        self.usage.load.hear(fresh, Instant::now());
    }
    pub(super) fn usage_window(&mut self, ctx: &egui::Context) -> Option<Action> {
        if !self.usage.open {
            self.usage.watch = None;
            return None;
        }
        let watch = self.usage.watch.get_or_insert_with(Watch::new);
        if watch.asked.elapsed() >= PACE {
            watch.ask();
        }
        ctx.request_repaint_after(PACE);
        let shell = window::Shell {
            id: egui::Id::new("System Usage"),
            title: "System Usage",
            size: vec2(WIDTH + 12., 215.),
            least: vec2(WIDTH + 12., 60.),
        };
        let (open, key) = window::show(ctx, &shell, |ui| self.usage_face(ui));
        self.usage.open = open;
        key
    }
    fn usage_face(&mut self, ui: &mut egui::Ui) {
        let Usage {
            load,
            watch,
            folded,
            ..
        } = &mut self.usage;
        let Some(watch) = watch else { return };
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
                if section(ui, "CPU Usage", &mut folded[0]) {
                    let peak = load.peak.map(|p| p.0);
                    row(ui, "Total", Some(load.now), peak, &percent(load.now));
                    // All that runs there, as the system does not tell apart.
                    for (n, cpu) in watch.system.cpus().iter().enumerate() {
                        let used = cpu.cpu_usage() / 100.;
                        let name = format!("CPU {}", n + 1);
                        row(ui, &name, Some(used), None, &percent(used));
                    }
                }
                if section(ui, "Activity", &mut folded[1]) {
                    let disk = format!("{:.1} MB/s", watch.disk / 1e6);
                    row(ui, "Disk", None, None, &disk);
                    let part = watch.memory();
                    row(ui, "Memory", Some(part), None, &percent(part));
                }
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_highest_load_is_marked_for_three_seconds() {
        let start = Instant::now();
        let after = |s: f32| start + Duration::from_secs_f32(s);
        let mut load = Load::default();
        load.hear(Some(0.5), start);
        load.hear(Some(0.2), after(0.1));
        assert_eq!(load.peak.unwrap().0, 0.5);
        assert!(load.now < 0.5 && load.now > 0.2);
        load.hear(Some(0.7), after(2.));
        load.hear(Some(0.1), after(4.9));
        assert_eq!(load.peak.unwrap().0, 0.7);
        load.hear(Some(0.1), after(5.1));
        assert_eq!(load.peak.unwrap().0, 0.1);
    }
    #[test]
    fn the_load_falls_with_time_and_ends_with_the_playback() {
        let start = Instant::now();
        let after = |s: f32| start + Duration::from_secs_f32(s);
        let (mut often, mut once) = (Load::default(), Load::default());
        for load in [&mut often, &mut once] {
            load.hear(Some(1.), start);
        }
        (1..=100).for_each(|n| often.hear(Some(0.), after(n as f32 / 100.)));
        once.hear(Some(0.), after(1.));
        assert!((often.now - once.now).abs() < 0.001 && once.now < 0.1);
        // The mark is never below the bar.
        once.hear(Some(1.), after(2.));
        once.hear(Some(0.), after(5.01));
        assert!(once.peak.unwrap().0 >= once.now);
        often.hear(None, after(1.1));
        assert_eq!((often.now, often.peak.unwrap().0), (0., 1.));
    }
    #[test]
    fn the_window_shows_this_computer() {
        let mut studio = Studio::default();
        studio.usage.open = true;
        let ctx = egui::Context::default();
        let mut words = vec![];
        for _ in 0..3 {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(1000., 700.))),
                ..Default::default()
            };
            let out = ctx.run(input, |ctx| _ = studio.floats(ctx, true));
            let text = out.shapes.iter().filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => Some(t.galley.text().to_owned()),
                _ => None,
            });
            words = text.collect();
        }
        for name in ["Total", "CPU 1"] {
            assert!(words.iter().any(|w| w == name), "{name}: {words:?}");
        }
        let watch = studio.usage.watch.as_ref().unwrap();
        assert!(watch.memory() > 0. && watch.memory() < 1.);
        studio.usage.open = false;
        studio.floats(&ctx, true);
        assert!(studio.usage.watch.is_none());
    }
}
