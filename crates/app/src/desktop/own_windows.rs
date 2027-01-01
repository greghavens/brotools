//! The windows that plug-ins of others have themselves. Each goes with a plug-in window of
//! ours, which has the bar above it, and shows the controls as sliders instead on a click.
//! What a hand moves in there counts as if it was moved in ours.
use super::*;
use brotools_hosting::{
    Hosting,
    wire::{HandMove, Pane, Show},
};
use std::collections::{BTreeMap, BTreeSet};

/// How often what was moved in there is fetched.
const LOOKS: Duration = Duration::from_millis(16);
/// One that closes before anybody has seen it open.
const SOON: Duration = Duration::from_secs(2);

/// What a plug-in window of ours knows of the other one.
#[derive(Clone, Default)]
pub(super) struct Own {
    /// For which insert that is.
    of: u64,
    /// The sliders show instead.
    pub sliders: bool,
    /// Why it has no window.
    pub why: Option<String>,
}
/// One that is open, or is to be.
struct Shown {
    instance: u64,
    hosting: Arc<Hosting>,
    seen: bool,
    since: Instant,
    /// The controls that a hand is on.
    held: BTreeSet<u32>,
}
#[derive(Default)]
pub(super) struct Owns {
    shown: Vec<Shown>,
    /// The main window, for those that are to stay above it. Zero if nobody else can know it.
    above: u64,
    /// Plug-ins that were found to have none, and why. They are not tried by themselves.
    none: BTreeMap<(String, String), String>,
}
impl Owns {
    pub fn holding(&self) -> bool {
        self.shown.iter().any(|s| !s.held.is_empty())
    }
}
impl Studio {
    /// Notes which window is the main one.
    pub(super) fn note_window(&mut self, frame: &eframe::Frame) {
        use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
        let handle = frame.window_handle().map(|h| h.as_raw());
        self.rack.owns.above = match handle {
            #[cfg(target_os = "linux")]
            Ok(RawWindowHandle::Xlib(h)) => h.window,
            Ok(RawWindowHandle::Xcb(h)) => h.window.get().into(),
            Ok(RawWindowHandle::Win32(h)) => h.hwnd.get() as u64,
            // Wayland and the Mac have no name for it that another program could use.
            _ => 0,
        };
    }
    /// Opens and closes them, and takes what was moved in there. Once in each picture.
    pub(super) fn poll_owns(&mut self, ctx: &egui::Context) {
        let plugs = self.hosts.plugs().cloned();
        let mut wanted = vec![];
        for rack in &mut self.rack.open {
            let track = self.doc.as_ref().and_then(|d| d.tracks.get(rack.track));
            let insert = track.and_then(|t| t.inserts.get(rack.slot));
            let Some((track, own)) = track.zip(insert.and_then(|i| i.foreign.as_ref())) else {
                continue;
            };
            if rack.own.of != own.instance {
                let why = self
                    .rack
                    .owns
                    .none
                    .get(&(own.format.clone(), own.id.clone()));
                rack.own = Own {
                    of: own.instance,
                    sliders: why.is_some(),
                    why: why.cloned(),
                };
            }
            let hosting = plugs.as_ref().and_then(|p| p.hosting(own.instance));
            if let Some(hosting) = hosting.filter(|_| !rack.own.sliders) {
                let title = format!("{} · {}", track.name, own.name);
                wanted.push((own.instance, hosting, title));
            }
        }
        let gone = (self.rack.owns.shown).extract_if(.., |s| {
            !wanted.iter().any(|(_, h, _)| Arc::ptr_eq(h, &s.hosting))
        });
        for old in gone.collect::<Vec<_>>() {
            old.hosting.hide();
            self.let_go_own(old.instance, None);
        }
        for (instance, hosting, title) in wanted {
            let mut all = self.rack.owns.shown.iter();
            if all.any(|s| Arc::ptr_eq(&s.hosting, &hosting)) {
                continue;
            }
            // Nothing from a window before this one.
            drop(hosting.take_hands());
            hosting.show(Show {
                title,
                above: self.rack.owns.above,
                scale: ctx.pixels_per_point(),
            });
            self.rack.owns.shown.push(Shown {
                instance,
                hosting,
                seen: false,
                since: Instant::now(),
                held: BTreeSet::new(),
            });
        }
        // Behind a dialog nothing is edited. What is moved meanwhile waits.
        let free = !self.dialog_open();
        for n in 0..self.rack.owns.shown.len() {
            let own = &mut self.rack.owns.shown[n];
            let (instance, hosting) = (own.instance, own.hosting.clone());
            let pane = hosting.pane();
            own.seen |= pane == Pane::Open;
            let (seen, late) = (own.seen, own.since.elapsed() > SOON);
            if free {
                for hand in hosting.take_hands() {
                    self.heed_own(n, instance, &hosting, hand);
                }
            }
            let why = match pane {
                Pane::None(why) => Some(why),
                Pane::Closed if seen || late => None,
                _ => continue,
            };
            let doc = self.doc.as_ref();
            let all = doc.iter().flat_map(|d| &d.tracks).flat_map(|t| &t.inserts);
            let own = (all.filter_map(|i| i.foreign.as_ref())).find(|f| f.instance == instance);
            if let (Some(why), Some(own), false) = (&why, own, seen) {
                let name = (own.format.clone(), own.id.clone());
                self.rack.owns.none.insert(name, why.clone());
            }
            let mut open = self.rack.open.iter_mut();
            if let Some(rack) = open.find(|r| r.own.of == instance) {
                (rack.own.sliders, rack.own.why) = (true, why);
            }
            // It is hidden in the next picture, as nobody wants it any more.
            ctx.request_repaint();
        }
        if !self.rack.owns.shown.is_empty() {
            ctx.request_repaint_after(LOOKS);
        }
    }
    /// A hand in there has let go of this control, or of all.
    fn let_go_own(&mut self, instance: u64, id: Option<u32>) {
        self.let_go(|hand, _| match hand {
            riding::Hand::Own(of, control) => of == instance && id.is_none_or(|id| id == control),
            _ => false,
        });
    }
    fn heed_own(&mut self, n: usize, instance: u64, hosting: &Hosting, hand: HandMove) {
        let held = &mut self.rack.owns.shown[n].held;
        let (id, to) = match hand {
            HandMove::On(id) => {
                held.insert(id);
                (id, None)
            }
            HandMove::To(id, value) => (id, Some(value)),
            HandMove::Off(id) => {
                held.remove(&id);
                return self.let_go_own(instance, Some(id));
            }
            HandMove::AllOff => {
                held.clear();
                return self.let_go_own(instance, None);
            }
        };
        let holds = held.contains(&id);
        let Some(doc) = &self.doc else { return };
        let place = doc.tracks.iter().enumerate().find_map(|(i, t)| {
            let own = |i: &brotools_engine::plugins::Insert| {
                let own = i.foreign.as_ref();
                own.is_some_and(|f| f.instance == instance)
            };
            Some((i, t.inserts.iter().position(own)?))
        });
        let Some((track, slot)) = place else { return };
        let Ok(short) = u8::try_from(slot) else {
            return;
        };
        let knobs = hosting.knobs();
        let knob = knobs.iter().find(|k| k.id == id && !k.kind.shows);
        let next = self.riding.insert_shown(doc, track, slot, self.cursor);
        let (Some(knob), Some(mut next)) = (knob, next) else {
            return;
        };
        let last = std::mem::replace(&mut self.riding.hand, riding::Hand::Own(instance, id));
        match (to, &mut next.foreign) {
            (Some(value), Some(own)) => {
                own.values.insert(id, knob.fits(value));
                self.turn_plugs(track, slot, &next);
            }
            _ => {
                self.begin_gesture();
                self.touch(track, riding::What::Plugin(short, id));
            }
        }
        self.riding.hand = last;
        if !holds {
            self.let_go_own(instance, Some(id));
        }
    }
}
/// Which of the two shows, in the bar.
pub(super) fn choice(ui: &mut egui::Ui, all: Rect, own: &mut Own) {
    let at = |left: f32, wide: f32| Rect::from_min_size(all.min + vec2(left, 63.), vec2(wide, 17.));
    for (x, wide, name, help, sliders) in [
        (
            7.,
            82.,
            "Plug-In Window",
            "Open the plug-in's own window",
            false,
        ),
        (91., 39., "Sliders", "Show all controls as sliders", true),
    ] {
        let face = skin::Key::new(name, help).lit(own.sliders == sliders, skin::HEAD);
        if window::plate(ui, at(x, wide), face, name).clicked() && own.sliders != sliders {
            (own.sliders, own.why) = (sliders, None);
        }
    }
    if let Some(why) = &own.why {
        let place = Rect::from_min_max(all.min + vec2(141., 63.), all.max - vec2(8., 4.));
        let mut all = why.chars();
        let first = all.next().into_iter().flat_map(char::to_uppercase);
        let why = first.chain(all).collect::<String>();
        tracks::fitted(ui, place, 10., skin::HEAD, &why);
    }
}
