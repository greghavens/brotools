//! The windows that plug-ins of others have themselves. Each goes with a plug-in window of
//! ours, which has the bar above it, and shows the controls as sliders instead on a click.
//! What a hand moves in there counts as if it was moved in ours.
use super::*;
use brotools_hosting::{
    Event, Hosting,
    wire::{HandMove, Pane, Show},
};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// How often what was moved in there is fetched.
const LOOKS: Duration = Duration::from_millis(16);
/// So long their ends are waited for, if that has to be at once.
const ENDS: Duration = Duration::from_secs(1);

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
/// One that is open, or is to be. It stays until its end has come, as what was moved before
/// that still counts, also if that waits behind a dialog.
struct Shown {
    instance: u64,
    hosting: Arc<Hosting>,
    seen: bool,
    /// It was told to close.
    closes: bool,
    /// What is still to be taken up, in order.
    row: VecDeque<Event>,
    /// The controls that a hand is on.
    held: BTreeSet<u32>,
}
#[derive(Default)]
pub(super) struct Owns {
    shown: Vec<Shown>,
    /// The main window, for those that are to stay above it. Zero if nobody else can know it.
    above: u64,
    /// Inserts whose plug-in did not open one, and why. They are not tried by themselves.
    none: BTreeMap<u64, String>,
    /// The insert that the open step to undo belongs to.
    step: Option<u64>,
}
impl Owns {
    pub fn holding(&self) -> bool {
        self.shown.iter().any(|s| !s.held.is_empty())
    }
    /// Whether the window of this insert is open, or about to be.
    pub fn shows(&self, instance: u64) -> bool {
        let mut all = self.shown.iter();
        all.any(|s| s.instance == instance && !s.closes)
    }
    /// Another session begins.
    pub fn forget(&mut self) {
        self.none.clear();
    }
}
impl plugins::Racks {
    /// A plug-in is to get other settings, for which it has another number, and is shown as
    /// before once it has them. Its window takes nothing any more until then.
    fn keep_own(&mut self, old: u64, new: u64) {
        self.owns.close(old);
        let racks = self.open.iter_mut().filter(|r| r.own.of == old);
        racks.for_each(|r| r.own.of = new);
    }
}
impl Owns {
    pub(super) fn close(&mut self, of: u64) {
        for own in self.shown.iter_mut().filter(|s| s.instance == of) {
            if !std::mem::replace(&mut own.closes, true) {
                own.hosting.hide();
            }
        }
    }
}
impl Studio {
    /// Takes come with what they began with, also while they are counted off.
    pub(super) fn takes(&self) -> bool {
        let counts = |p: &Playback| p.ctrl.waits.load(Relaxed) > 0;
        self.tape.live.is_some()
            || self.recording.is_some()
            || self.playback.as_ref().is_some_and(counts)
    }
    /// The controls of the plug-ins at these places that automation has elsewhere at rest with
    /// the settings in this session than with those in the open one. None if nobody knows
    /// where that is.
    pub(super) fn others_at_rest(
        &self,
        doc: &Session,
        places: &[[usize; 2]],
    ) -> Option<Vec<Vec<u32>>> {
        let old = self.doc.as_ref()?;
        let all = places.iter().map(|[i, n]| {
            let [a, b] = [old, doc].map(|d| self.riding.insert_now(d, *i, *n, self.cursor));
            let own = b.foreign.as_ref()?;
            let before = &a.foreign.as_ref()?.values;
            let rests = |id: &&u32| b.moves.get(&id.to_string()).is_none_or(|p| p.is_empty());
            let ids = own.automated.keys().filter(rests);
            let ids = ids.filter(|id| before.get(**id) != own.values.get(**id));
            let known = |id: &u32| own.values.get(*id).map(|_| *id);
            ids.map(known).collect::<Option<Vec<_>>>()
        });
        all.collect()
    }
    /// The plug-ins at these places have other settings in this session than in the open one.
    pub(super) fn lay_owns(&mut self, doc: &Session, places: &[[usize; 2]]) {
        for [i, n] in places {
            let of = |d: &Session| {
                let own = d.tracks[*i].inserts[*n].foreign.as_ref();
                own.map_or(0, |f| f.instance)
            };
            let old = self.doc.as_ref().map_or(0, of);
            self.rack.keep_own(old, of(doc));
        }
    }
    /// Ends whatever a hand is on in these windows, ahead of other settings for them.
    pub(super) fn end_hands(&mut self, of: impl Fn(u64) -> bool) {
        let mut shown = std::mem::take(&mut self.rack.owns.shown);
        for own in shown.iter_mut().filter(|s| of(s.instance)) {
            self.end_own(own, None);
        }
        self.rack.owns.shown = shown;
    }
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
        let takes = self.takes();
        let plugs = self.hosts.plugs().cloned();
        let mut wanted = vec![];
        // They go with ours, also while those are hidden.
        let all = self.rack.open.iter_mut();
        for rack in all.filter(|_| !window::hides(ctx)) {
            let track = self.doc.as_ref().and_then(|d| d.tracks.get(rack.track));
            let insert = track.and_then(|t| t.inserts.get(rack.slot));
            let Some((track, own)) = track.zip(insert.and_then(|i| i.foreign.as_ref())) else {
                continue;
            };
            if rack.own.of != own.instance {
                let why = self.rack.owns.none.get(&own.instance).cloned();
                rack.own = Own {
                    of: own.instance,
                    sliders: why.is_some(),
                    why,
                };
            }
            let waits = |p: &&brotools_hosting::Plugs| {
                let wanted = self.rack.wanted.as_ref();
                let wanted = wanted.is_some_and(|w| w.changes(own.instance));
                wanted && !takes || p.is_laying(own.instance)
            };
            let there = plugs.as_ref().filter(|p| !waits(p));
            let hosting = there.and_then(|p| p.hosting(own.instance));
            if let Some(hosting) = hosting.filter(|_| !rack.own.sliders) {
                let title = format!("{} · {}", track.name, own.name);
                wanted.push((own.instance, hosting, title));
            }
        }
        for own in &mut self.rack.owns.shown {
            let stays = wanted.iter().any(|(_, h, _)| Arc::ptr_eq(h, &own.hosting));
            if !stays && !std::mem::replace(&mut own.closes, true) {
                own.hosting.hide();
            }
        }
        // Behind a dialog nothing is opened or edited. What is moved meanwhile waits.
        let free = !self.dialog_open();
        for (instance, hosting, title) in wanted.into_iter().filter(|_| free) {
            let mut all = self.rack.owns.shown.iter();
            // One that closes is over first.
            if all.any(|s| Arc::ptr_eq(&s.hosting, &hosting)) {
                continue;
            }
            hosting.show(Show {
                title,
                above: self.rack.owns.above,
                scale: ctx.pixels_per_point(),
                ..Show::default()
            });
            self.rack.owns.shown.push(Shown {
                instance,
                hosting,
                seen: false,
                closes: false,
                row: VecDeque::new(),
                held: BTreeSet::new(),
            });
        }
        self.take_owns(free);
        if !self.rack.owns.shown.is_empty() {
            ctx.request_repaint_after(LOOKS);
        }
    }
    /// Closes them all, and the session has every edit from before that. For when another
    /// one is to take its place, or somebody asks whether there are changes. They are opened
    /// again if it stays.
    pub(super) fn settle_owns(&mut self) {
        for own in &mut self.rack.owns.shown {
            if !std::mem::replace(&mut own.closes, true) {
                own.hosting.hide();
            }
        }
        // One that hangs is not waited for.
        let until = Instant::now() + ENDS;
        let open = |s: &Shown| s.hosting.is_shown();
        while self.rack.owns.shown.iter().any(open) && Instant::now() < until {
            thread::sleep(Duration::from_millis(1));
        }
        self.take_owns(true);
    }
    /// Takes what was moved in there, if it is `free` to be edited.
    fn take_owns(&mut self, free: bool) {
        let plugs = self.hosts.plugs().cloned();
        for mut own in std::mem::take(&mut self.rack.owns.shown) {
            own.row.extend(own.hosting.events());
            let now = plugs.as_ref().and_then(|p| p.hosting(own.instance));
            let same = now.is_some_and(|h| Arc::ptr_eq(&h, &own.hosting));
            let mut over = None;
            while let Some(event) = own.row.pop_front() {
                match event {
                    Event::Hand(hand) if !free => {
                        own.row.push_front(Event::Hand(hand));
                        break;
                    }
                    // The insert can be gone, or have another plug-in by now.
                    Event::Hand(hand) if same => self.heed_own(&mut own, hand),
                    Event::Hand(_) => {}
                    Event::Pane(Pane::Open) => own.seen = true,
                    Event::Pane(pane) => {
                        over = Some(pane);
                        break;
                    }
                }
            }
            let Some(pane) = over else {
                self.rack.owns.shown.push(own);
                continue;
            };
            self.end_own(&mut own, None);
            let why = match pane {
                // It comes back with the plug-in that is opened in its place.
                Pane::Coming => continue,
                Pane::None(why) => Some(why),
                _ => None,
            };
            if let (Some(why), false) = (&why, own.seen) {
                self.rack.owns.none.insert(own.instance, why.clone());
            }
            let mut open = self.rack.open.iter_mut();
            if !own.closes
                && let Some(rack) = open.find(|r| r.own.of == own.instance)
            {
                (rack.own.sliders, rack.own.why) = (true, why);
            }
        }
    }
    /// A hand in there has let go of this control, or of all. With the last one the step to
    /// undo ends: whatever one plug-in has moved at the same time is one step.
    fn end_own(&mut self, own: &mut Shown, id: Option<u32>) {
        let any = !own.held.is_empty();
        own.held.retain(|h| id.is_some_and(|id| id != *h));
        let instance = own.instance;
        self.let_go(|hand, _| match hand {
            riding::Hand::Own(of, control) => of == instance && id.is_none_or(|id| id == control),
            _ => false,
        });
        if any && own.held.is_empty() && self.rack.owns.step.take_if(|s| *s == instance).is_some() {
            self.commit_pending_mix();
            self.rack.part_gesture();
        }
    }
    fn heed_own(&mut self, own: &mut Shown, hand: HandMove) {
        let instance = own.instance;
        let (id, to) = match hand {
            HandMove::On(id) => (id, None),
            HandMove::To(id, value) => (id, Some(value)),
            HandMove::Off(id) => return self.end_own(own, Some(id)),
            HandMove::AllOff => return self.end_own(own, None),
        };
        let Some(doc) = &self.doc else { return };
        let place = doc.tracks.iter().enumerate().find_map(|(i, t)| {
            let all = t.inserts.iter().map(|i| i.foreign.as_ref());
            let mut all = all.map(|f| f.is_some_and(|f| f.instance == instance));
            Some((i, all.position(|is| is)?))
        });
        let Some((track, slot)) = place else { return };
        let Ok(short) = u8::try_from(slot) else {
            return;
        };
        let knobs = own.hosting.knobs();
        let Some(knob) = knobs.iter().find(|k| k.id == id && !k.kind.shows) else {
            return;
        };
        let what = riding::What::Plugin(short, id);
        let frozen = doc.tracks[track].holds_insert(slot);
        if frozen || !self.is_loose(track, what) {
            let name = &doc.tracks[track].name;
            self.status = format!("Error · {name} is frozen. Unfreeze it to edit it.");
            if !frozen {
                self.tell_kept(track, what);
            }
            return own.hosting.refuse(id);
        }
        // What was set before, also by a hand in another plug-in, is a step of its own.
        if own.held.is_empty() || self.rack.owns.step != Some(instance) {
            self.commit_pending_mix();
            self.rack.part_gesture();
            self.rack.owns.step = Some(instance);
        }
        let brief = to.is_some() && !own.held.contains(&id);
        own.held.insert(id);
        let last = std::mem::replace(&mut self.riding.hand, riding::Hand::Own(instance, id));
        match to {
            Some(value) => {
                let doc = self.doc.as_ref();
                let next = doc.and_then(|d| {
                    let shown = self.riding.insert_shown(d, track, slot, self.cursor);
                    shown.filter(|i| i.foreign.is_some())
                });
                if let Some(mut next) = next {
                    if let Some(own) = &mut next.foreign {
                        own.values.insert(id, knob.fits(value));
                    }
                    self.turn_plugs(track, slot, &next);
                }
            }
            None => {
                self.begin_gesture();
                self.touch(track, what);
            }
        }
        self.riding.hand = last;
        if brief {
            self.end_own(own, Some(id));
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
        let face = skin::Key::new(name, help).lit(own.sliders == sliders, skin::PICKED);
        if window::plate(ui, at(x, wide), face, name).clicked() && own.sliders != sliders {
            (own.sliders, own.why) = (sliders, None);
        }
    }
    if let Some(why) = &own.why {
        let place = Rect::from_min_max(all.min + vec2(270., 63.), all.max - vec2(8., 4.));
        let mut all = why.chars();
        let first = all.next().into_iter().flat_map(char::to_uppercase);
        let why = first.chain(all).collect::<String>();
        tracks::fitted(ui, place, 10., skin::HEAD, &why);
    }
}
