//! The Score Editor: the notes of several tracks on pages with staves. It is a MIDI
//! Editor with another view, so tools, keys and commands are the same.
use super::*;
use brotools_engine::midi::Score;
use brotools_engine::notation::{
    self, Clef, Long, Look, Piece, ScoreSetup, Sound, Spacing, Spans, Time, WHOLE,
};
use egui::{Button, Pos2, RichText};
use midi_editor::Editor;
use roll::{Did, Id, Pane, Rows, Value};
use rulers::Bars;
use signs::{HEAD_WIDE, Pen, beams};
use skin::*;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    ops::Range,
};

pub(super) mod print;

/// The space between two lines of a staff. All of a page is measured by it, and staves of
/// another size make the page larger or smaller.
const SPACE: f32 = 6.;
/// Between two pages.
const GAP: f32 = 14.;
/// Empty bars behind the last note, where the score is not ended.
const EMPTY: usize = 8;
/// The least room that a page number takes at the bottom, in points.
const FOOT: f32 = 12.;
/// Where the composer ends below the margin, in points.
const HEAD: f32 = 42.;
/// Bars that are wider are set closer where they are alone on a system, down to this. Any
/// page of the usual size has room for it.
const DENSE: f32 = 45. * SPACE;
/// What can be set, in points.
const STAFF_SIZE: Range<f32> = 8.0..100.0;
const APART: Range<f32> = 0.0..300.0;
const MARGINS: Range<f32> = 0.0..200.0;
const MOST_BARS: usize = 20_000;
const PAPER: C = C::from_rgb(250, 249, 245);
const INK: C = C::from_rgb(20, 20, 24);
const CHOSEN: C = C::from_rgb(28, 106, 214);

#[derive(Clone, PartialEq)]
struct Bar {
    ticks: Range<u64>,
    /// Where it begins, counted in parts of a whole note.
    at: i64,
    meter: (u8, u32),
    time: Time,
    sharps: i32,
    chords: Vec<(u64, String)>,
    /// It is cut to a length that no notes have, so it shows as the nearest one.
    rounded: bool,
    /// The room for its signs, and for its notes.
    lead: f32,
    wide: f32,
}
/// One staff through the whole score.
struct Stave {
    track: usize,
    clef: Clef,
    look: Look,
    name: String,
    voices: [Spans; 2],
    /// Notes that are the very same as another one.
    twins: HashMap<usize, Vec<usize>>,
    /// Where anything begins or ends.
    edges: Vec<i64>,
}
#[derive(Clone)]
struct System {
    bars: Range<usize>,
    page: usize,
    /// Of the lowest line of its first staff.
    top: f32,
    /// Where its first bar begins, and how much wider notes are set than they need.
    left: f32,
    stretch: f32,
}
/// What the pages were laid out from.
#[derive(Default, PartialEq)]
struct Seen {
    shown: Vec<usize>,
    looks: Vec<(Look, String)>,
    setup: ScoreSetup,
    ended: bool,
}
type Events = Vec<Arc<Vec<brotools_engine::midi::Event>>>;
/// The pages of a window, until anything on them changes.
#[derive(Default)]
struct Pages {
    seen: Seen,
    events: Events,
    song: Option<Arc<brotools_engine::Song>>,
    bars: Vec<Bar>,
    staves: Vec<Stave>,
    systems: Vec<System>,
    size: egui::Vec2,
    /// How large all of that is in points.
    scale: f32,
    /// Top, bottom, left and right.
    margins: [f32; 4],
    /// Between the lowest lines of two staves, and of two systems.
    staff: f32,
    system: f32,
    /// From the lowest line of the composer to the first staff.
    title: f32,
    /// All of it is smaller than it was set, as the pages have no room for more.
    smaller: bool,
    count: usize,
    /// There are more bars than are shown.
    cut: bool,
}
enum Draft {
    Setup(ScoreSetup),
    Track(usize, Look),
}
#[derive(Default)]
pub(super) struct Sheet {
    /// It ends behind the last note.
    ended: bool,
    pages: Arc<Pages>,
    /// The system that the mouse works on, until its button is up.
    owner: Option<usize>,
    meters: Option<rulers::Meters>,
    /// The file is written once the pages are up to date.
    export: bool,
    draft: Option<Draft>,
    /// Score Setup and Print Score were asked for.
    pub asks: [bool; 2],
    print: Option<print::Print>,
    /// The system that was played last, which the view has followed.
    played: Option<usize>,
}
/// The staves of a track on one system.
struct Lines {
    track: usize,
    look: Look,
    /// The step on the lowest line of each staff, and where that is.
    lines: Vec<(i32, f32)>,
}
/// A system for the hand that moves notes: every place on it is a key, and the other way
/// around, for the track and the bar it is in.
pub(super) struct Ruled {
    tracks: Vec<Lines>,
    /// The track that the mouse is on.
    own: usize,
    /// The signature from each of these ticks on.
    keys: Vec<(u64, i32)>,
    /// Half a space.
    half: f32,
    /// Where the heads of notes are drawn.
    heads: HashMap<Id, Pos2>,
}
impl Ruled {
    fn sharps(&self, look: &Look, tick: u64) -> i32 {
        let n = self.keys.partition_point(|k| k.0 <= tick).max(1) - 1;
        notation::transposed(self.keys.get(n).map_or(0, |k| k.1), look.transpose)
    }
    /// The step of a key as it is written there.
    fn step(&self, look: &Look, tick: u64, key: u8) -> i32 {
        let written = i32::from(key) + i32::from(look.transpose);
        notation::spell(written, self.sharps(look, tick)).0
    }
    fn key_of(&self, look: &Look, tick: u64, step: i32) -> Option<u8> {
        let key = notation::sounded(step, self.sharps(look, tick)) - i32::from(look.transpose);
        u8::try_from(key).ok().filter(|k| *k < 128)
    }
    /// The step at a height, which never rises on the way down. Between the two staves of
    /// a track the nearer one counts, and each ends where the other begins.
    pub fn at(&self, y: f32, tick: u64) -> i32 {
        let own = &self.tracks[self.own];
        let step = |(low, at): (i32, f32)| low + ((at - y) / self.half).round() as i32;
        let [upper, lower] = own.lines[..] else {
            return step(own.lines[0]);
        };
        let edge = self.step(&own.look, tick, own.look.split);
        let place = |(low, at): (i32, f32), step: i32| at - (step - low) as f32 * self.half;
        if y <= (place(upper, edge) + place(lower, edge - 1)) / 2. {
            step(upper).max(edge)
        } else {
            step(lower).min(edge - 1)
        }
    }
    /// The nearest key that there is.
    pub fn key(&self, y: f32, tick: u64) -> u8 {
        let look = &self.tracks[self.own].look;
        let mut step = self.at(y, tick);
        loop {
            let key = notation::sounded(step, self.sharps(look, tick)) - i32::from(look.transpose);
            match key {
                ..0 => step += 1,
                128.. => step -= 1,
                key => return key as u8,
            }
        }
    }
    /// The key of a note of any track so many steps further up, at another place.
    pub fn moved(&self, track: usize, (key, from): (u8, u64), to: u64, up: i64) -> Option<u8> {
        if up == 0 {
            return Some(key);
        }
        let look = &self.tracks.iter().find(|t| t.track == track)?.look;
        let step = self.step(look, from, key) + i32::try_from(up).ok()?;
        self.key_of(look, to, step)
    }
    /// The head of a note, as far as it is on this system.
    pub fn head(&self, id: Id) -> Option<Rect> {
        self.heads.get(&id).map(|at| self.around(*at))
    }
    /// Where the head of a new note would be.
    pub fn ghost(&self, track: usize, key: u8, tick: u64, x: f32) -> Option<Rect> {
        let own = self.tracks.iter().find(|t| t.track == track)?;
        let lower = own.lines.len() > 1 && key < own.look.split;
        let (low, at) = own.lines[usize::from(lower)];
        let step = self.step(&own.look, tick, key);
        Some(self.around(pos2(x, at - (step - low) as f32 * self.half)))
    }
    fn around(&self, at: Pos2) -> Rect {
        let size = vec2(HEAD_WIDE, 1.) * self.half * 2.;
        Rect::from_min_size(at - vec2(0., self.half), size)
    }
}

impl Pages {
    fn music_xml(&self) -> String {
        let parts = self.staves.iter().map(|stave| notation::Part {
            name: stave.name.clone(),
            clef: stave.clef,
            transpose: stave.look.transpose,
        });
        let bars = self.bars.iter().map(|b| (b.meter.0, b.meter.1, b.sharps));
        let (parts, bars) = (parts.collect::<Vec<_>>(), bars.collect::<Vec<_>>());
        let own = |part: usize, bar: usize| self.engraved(&self.staves[part], bar);
        notation::music_xml_with_chords(&self.seen.setup, &parts, &bars, own, |i| {
            let bar = &self.bars[i];
            let span = (bar.ticks.end - bar.ticks.start).max(1) as f64;
            bar.chords
                .iter()
                .map(|(tick, label)| {
                    let offset = (*tick - bar.ticks.start) as f64 * f64::from(bar.time.long) / span;
                    (offset, label.as_str())
                })
                .collect()
        })
    }
    fn fits(&self, doc: &Session, seen: &Seen) -> bool {
        let now = doc.tracks.iter().filter_map(|t| t.midi.as_ref());
        let same = now.clone().count() == self.events.len()
            && now
                .zip(&self.events)
                .all(|(m, e)| Arc::ptr_eq(&m.events, e));
        let song = match (&self.song, &doc.song) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (a, b) => a.is_none() && b.is_none(),
        };
        same && song && self.seen == *seen && !self.bars.is_empty()
    }
    fn new(doc: &Session, score: &Score, bars: &Bars, seen: Seen) -> Self {
        let [wide, high] = seen.setup.page().1;
        let space = &seen.setup.spacing;
        let points = |n: u32, range: Range<f32>| (n as f32 / 100.).clamp(range.start, range.end);
        let scale = points(space.staff, STAFF_SIZE) / (4. * SPACE);
        let apart = |n: u32| points(n, APART) / scale;
        let [staff, system] = [space.staves, space.systems].map(|n| apart(n) + 4. * SPACE);
        let margins = space.margins.map(|n| points(n, MARGINS));
        let midi = doc.tracks.iter().filter_map(|t| t.midi.as_ref());
        let events = midi.map(|m| m.events.clone()).collect::<Vec<_>>();
        let song = doc.song.iter().flat_map(|s| &s.events);
        let keys = song.chain(events.iter().flat_map(|e| e.iter()));
        let keys = keys.filter(|e| e.meta == Some(0x59) && !e.data.is_empty());
        let keys = keys.map(|e| (e.tick, i32::from(e.data[0] as i8).clamp(-7, 7)));
        let keys = keys.collect::<BTreeMap<_, _>>();
        let chords = doc.harmony(true);
        let ends = seen.shown.iter().filter_map(|t| {
            let events = roll::events(doc, *t);
            let notes = score.notes.get(*t)?.iter();
            notes
                .map(|n| events[n.off.unwrap_or(events.len() - 1)].tick)
                .max()
        });
        let end = ends
            .chain(chords.keys().next_back().map(|t| t.saturating_add(1)))
            .max()
            .unwrap_or(0);
        let whole = bars.ppq() * 4;
        let units = |ticks: u64| {
            let double = u128::from(ticks) * u128::from(WHOLE) * 2 / u128::from(whole);
            u32::try_from(double.div_ceil(2)).unwrap_or(u32::MAX)
        };
        let mut all = Vec::<Bar>::new();
        // Rounded notes can go on into the bars behind the last one.
        let (mut tick, mut at, mut more) = (0, 0, 2 + EMPTY);
        // One bar more tells whether they go beyond the last that is shown.
        while all.len() <= MOST_BARS {
            if tick >= end && !all.is_empty() {
                if more == 0 {
                    break;
                }
                more -= 1;
            }
            let ticks = bars.measure(tick);
            if ticks.end <= tick {
                break;
            }
            let meter = bars.signature(bars.frame(tick));
            let time = Time::new(meter.0, meter.1, units(ticks.end - ticks.start));
            let sharps = keys.range(..=ticks.start).next_back().map_or(0, |k| *k.1);
            all.push(Bar {
                at,
                meter,
                time,
                sharps,
                chords: chords
                    .range(ticks.clone())
                    .map(|(&tick, value)| (tick, value.label()))
                    .collect(),
                rounded: !(u128::from(ticks.end - ticks.start) * 64)
                    .is_multiple_of(u128::from(whole)),
                lead: 0.,
                wide: 0.,
                ticks: ticks.clone(),
            });
            at += i64::from(time.long);
            tick = ticks.end;
        }
        let mut staves = Vec::new();
        for (&track, (look, name)) in seen.shown.iter().zip(&seen.looks) {
            let events = roll::events(doc, track);
            let mut sounds = Vec::new();
            // The bar and the part of it. The end of a bar is the beginning of the next.
            let place = |tick: u64| {
                let n = all.partition_point(|b| b.ticks.start <= tick).max(1) - 1;
                let long = all[n].time.long;
                let off = units(tick.saturating_sub(all[n].ticks.start)).min(long);
                match look.nearest(off, long) {
                    off if off == long && n + 1 < all.len() => (n + 1, 0),
                    off => (n, off),
                }
            };
            for n in score.notes.get(track).into_iter().flatten() {
                if events[n.on].tick >= tick {
                    continue;
                }
                let (bar, off) = place(events[n.on].tick);
                let start = all[bar].at + i64::from(off);
                let (last, to) = place(events[n.off.unwrap_or(events.len() - 1)].tick);
                let least = all[bar].at + i64::from(look.next(off, all[bar].time.long));
                sounds.push(Sound {
                    start,
                    end: (all[last].at + i64::from(to)).max(least),
                    key: n.key,
                    id: n.on,
                });
            }
            let look = look.for_keys(sounds.iter().map(|s| s.key));
            let grand = look.clef == Clef::Grand;
            let (upper, lower) = match grand {
                true => sounds.into_iter().partition(|s| s.key >= look.split),
                false => (sounds, vec![]),
            };
            let clefs = match grand {
                true => vec![(Clef::Treble, upper), (Clef::Bass, lower)],
                false => vec![(look.clef, upper)],
            };
            for (n, (clef, mut sounds)) in clefs.into_iter().enumerate() {
                notation::settle(&mut sounds, look.overlap);
                let mut twins = HashMap::new();
                let voices = notation::voices(sounds, &mut twins);
                let own = voices.iter().flat_map(|v| v.all());
                let mut edges = own.flat_map(|s| [s.start, s.end]).collect::<Vec<_>>();
                edges.sort_unstable();
                edges.dedup();
                staves.push(Stave {
                    track,
                    clef,
                    look,
                    name: if n == 0 { name.clone() } else { String::new() },
                    voices,
                    twins,
                    edges,
                });
            }
        }
        let last = staves.iter().filter_map(|s| s.edges.last()).max();
        let last = last.map_or(1, |end| all.partition_point(|b| b.at < *end).max(1));
        let labels = all
            .iter()
            .rposition(|bar| !bar.chords.is_empty())
            .map_or(0, |i| i + 1);
        let last = last.max(labels);
        let cut = tick < end || last > MOST_BARS;
        let count = if seen.ended { last } else { last + EMPTY };
        all.truncate(count.min(MOST_BARS));
        let mut pages = Self {
            events,
            song: doc.song.clone(),
            bars: all,
            staves,
            systems: vec![],
            size: vec2(wide, high),
            scale,
            margins,
            staff,
            system,
            title: apart(space.title),
            smaller: false,
            count: 1,
            cut,
            seen,
        };
        pages.lay();
        pages
    }
    /// Names the bars that are not shown exactly.
    fn rounded(&self) -> Option<String> {
        let all = self.bars.iter().enumerate().filter(|b| b.1.rounded);
        let all = all.map(|b| (b.0 + 1).to_string()).collect::<Vec<_>>();
        let (first, more) = (all.iter().take(8), all.len().saturating_sub(8));
        let mut told = first.cloned().collect::<Vec<_>>().join(", ");
        if more > 0 {
            told += &format!(" and {more} more");
        }
        (!all.is_empty()).then(|| format!("rounded to 64th notes: bar {told}"))
    }
    /// Clef and signature at the beginning of a system.
    fn begins(&self, bar: usize) -> f32 {
        let of = |s: &Stave| notation::transposed(self.bars[bar].sharps, s.look.transpose);
        let signs = self.staves.iter().map(|s| of(s).unsigned_abs()).max();
        (3.6 + signs.unwrap_or(0) as f32) * SPACE
    }
    fn lay(&mut self) {
        for n in 0..self.bars.len() {
            let bar = &self.bars[n];
            // Notes of all staves stand at the same places.
            let mut near = bar.time.long;
            for stave in &self.staves {
                let end = bar.at + i64::from(bar.time.long);
                let first = stave.edges.partition_point(|e| *e < bar.at);
                let own = stave.edges[first..].iter().take_while(|e| **e < end);
                let mut places = own.copied().collect::<Vec<_>>();
                places.push(end);
                let gaps = places.windows(2).map(|p| (p[1] - p[0]) as u32);
                near = near.min(gaps.min().unwrap_or(near));
            }
            let last = n.checked_sub(1).map(|n| &self.bars[n]);
            let mut lead = 2.2 * SPACE;
            if last.is_none_or(|l| l.meter != bar.meter) {
                lead += 2.6 * SPACE;
            }
            if let Some(last) = last.filter(|l| l.sharps != bar.sharps) {
                let signs = bar.sharps.unsigned_abs().max(last.sharps.unsigned_abs());
                lead += (signs as f32 + 1.) * SPACE;
            }
            let steps = bar.time.long as f32 / near.max(3) as f32;
            let wide = (steps * 3.1)
                .max(9.)
                .max(bar.chords.len().min(16) as f32 * 5.)
                * SPACE;
            (self.bars[n].lead, self.bars[n].wide) = (lead, wide);
        }
        let titled = !self.seen.setup.title.is_empty() || !self.seen.setup.composer.is_empty();
        let deep = (self.staves.len().max(1) - 1) as f32 * self.staff;
        let [over, below] = self.reach();
        self.shrink(titled, deep, [over, below]);
        let [above, under, before, behind] = self.margins;
        // From the edges of a page to its first and last staff.
        let high = (above + 7. * SPACE).max(over);
        let low = self.size.y - (under.max(FOOT / self.scale) + 5. * SPACE).max(below);
        let right = self.size.x - behind;
        let head = match titled {
            true => HEAD / self.scale + self.title - 3. * SPACE,
            false => 10.,
        };
        let (mut page, mut top) = (0, high.max(above + head + 7. * SPACE));
        let mut first = 0;
        while first < self.bars.len() {
            let names = if first == 0 { 64. } else { 0. };
            let left = before + names + self.begins(first);
            let room = right - left;
            let (mut lead, mut wide, mut last) = (0., 0., first);
            while let Some(bar) = self.bars.get(last) {
                if last > first && lead + bar.lead + wide + bar.wide > room {
                    break;
                }
                (lead, wide) = (lead + bar.lead, wide + bar.wide);
                last += 1;
            }
            if !self.systems.is_empty() {
                top += deep + self.system;
                if top + deep > low {
                    (page, top) = (page + 1, high);
                }
            }
            let fill = ((room - lead) / wide).max(0.1);
            self.systems.push(System {
                bars: first..last,
                page,
                top,
                left,
                stretch: if last == self.bars.len() {
                    fill.min(1.)
                } else {
                    fill
                },
            });
            first = last;
        }
        self.count = page + 1;
    }
    /// How far the notes go beyond the lowest line of the first staff upwards, and of the
    /// last one downwards.
    fn reach(&self) -> [f32; 2] {
        let far = |stave: Option<&Stave>, up: bool| {
            let Some(stave) = stave else { return 0. };
            let way = if up { 1. } else { -1. };
            let [one, two] = &stave.voices;
            let (own, other) = if up { (one, two) } else { (two, one) };
            let most = |spans: &Spans, more: f32| {
                let steps = spans.all().iter().map(|s| {
                    let key = i32::from(s.key) + i32::from(stave.look.transpose);
                    way * (notation::spell(key, 0).0 - stave.clef.lowest()) as f32
                });
                steps.fold(0., f32::max) / 2. * SPACE + more * SPACE
            };
            // With two voices the stems go outwards, and otherwise only the signs do.
            match two.all().is_empty() {
                true => most(one, 1.5),
                false => most(own, 4.).max(most(other, 1.5)),
            }
        };
        [
            far(self.staves.first(), true),
            far(self.staves.last(), false),
        ]
    }
    /// Makes all of the music as small as it takes for the widest bar and the staves of a
    /// system to be on a page, and measures the pages by it. What fits stays as it is.
    fn shrink(&mut self, titled: bool, deep: f32, [over, below]: [f32; 2]) {
        let [above, under, before, behind] = self.margins;
        let wide = self.bars.iter().enumerate().map(|(n, bar)| {
            let names = if n == 0 { 64. } else { 0. };
            names + self.begins(n) + bar.lead + (bar.wide * 0.1).max(bar.wide.min(DENSE))
        });
        let wide = wide.fold(1., f32::max);
        let first = match titled {
            true => (above + HEAD, self.title + 4. * SPACE),
            false => (above, 10. + 7. * SPACE),
        };
        // Parts of a page that keep their size, and parts of the music.
        let tops = [first, (above, 7. * SPACE), (0., over)];
        let feet = [(under.max(FOOT), 5. * SPACE), (0., below)];
        let high = tops
            .iter()
            .flat_map(|t| feet.iter().map(move |f| (t.0 + f.0, t.1 + f.1)));
        let most = high.map(|(fixed, own)| (self.size.y - fixed) / (own + deep));
        let most = most.fold((self.size.x - before - behind) / wide, f32::min);
        if most < self.scale {
            // A bit less, as sums are not exact.
            (self.scale, self.smaller) = (most * 0.999, true);
        }
        self.size /= self.scale;
        self.margins = self.margins.map(|m| m / self.scale);
    }
    /// What is on a page beside the music. Its texts have sizes of their own.
    fn paper(&self, p: &egui::Painter, corner: Pos2, page: usize, zoom: f32) {
        let paper = Rect::from_min_size(corner, self.size * self.scale * zoom);
        p.rect_filled(paper, 0., PAPER);
        let font = |size: f32| FontId::proportional(size * zoom);
        let [above, under, _, behind] = self.margins.map(|m| m * self.scale);
        let foot = paper.center_bottom() - vec2(0., under.max(FOOT) / 2.) * zoom;
        p.text(foot, Align2::CENTER_CENTER, page + 1, font(8.), INK);
        // Long names are written smaller.
        let room = (self.size.x - self.margins[2] - self.margins[3]) * self.scale * zoom;
        let fitted = |words: &str, size: f32| {
            let long = p.layout_no_wrap(words.into(), font(size), INK).size().x;
            font(size * (room / long.max(1.)).min(1.))
        };
        if page == 0 {
            let setup = &self.seen.setup;
            let top = paper.center_top() + vec2(0., above) * zoom;
            p.text(
                top,
                Align2::CENTER_TOP,
                &setup.title,
                fitted(&setup.title, 20.),
                INK,
            );
            let at = paper.right_top() + vec2(-behind, above + 30.) * zoom;
            p.text(
                at,
                Align2::RIGHT_TOP,
                &setup.composer,
                fitted(&setup.composer, 10.),
                INK,
            );
        }
    }
    /// The pages as they are shown, but black on white.
    fn pdf(&self) -> Vec<u8> {
        // Texts stand on whole dots, which are small then.
        const FINE: f32 = 8.;
        let size = self.size * self.scale;
        let setup = &self.seen.setup;
        let mut out = pdf::Pdf::new(size, FINE, [(INK, C::BLACK), (PAPER, C::WHITE)]);
        let ctx = egui::Context::default();
        for (page, systems) in self.systems.chunk_by(|a, b| a.page == b.page).enumerate() {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size * FINE)),
                ..Default::default()
            };
            let drawn = ctx.run(input, |ctx| {
                let p = ctx.layer_painter(egui::LayerId::background());
                self.paper(&p, Pos2::ZERO, page, FINE);
                for system in systems {
                    let view = View {
                        pages: self,
                        system,
                        edges: self.edges(system),
                        page: Pos2::ZERO,
                        zoom: FINE * self.scale,
                    };
                    view.paint(&p, &BTreeSet::new());
                }
            });
            out.page(drawn.shapes.iter().map(|s| &s.shape));
        }
        out.finish(&setup.title, &setup.composer)
    }
    /// The voices of a staff in a bar: those that have notes, or one with a rest.
    fn engraved(&self, stave: &Stave, bar: usize) -> Vec<Vec<Piece>> {
        let own = &self.bars[bar];
        let (look, end) = (&stave.look, own.at + i64::from(own.time.long));
        let sharps = notation::transposed(own.sharps, look.transpose);
        let all = stave.voices.iter().map(|v| v.within(own.at, end));
        let mut all = all.filter(|s| !s.is_empty()).collect::<Vec<_>>();
        if all.is_empty() {
            all.push(vec![]);
        }
        let all = all.iter().map(|sounds| {
            notation::engrave(sounds, own.time, look.group(), sharps, look.transpose)
        });
        let mut all = all.collect::<Vec<_>>();
        if all.len() > 1 {
            notation::signs(&mut all, sharps, look.transpose);
        }
        all
    }
    /// The left edges of the bars of a system, and where the last one ends.
    fn edges(&self, system: &System) -> Vec<f32> {
        let mut at = system.left;
        let mut out = vec![at];
        for bar in &self.bars[system.bars.clone()] {
            at += bar.lead + bar.wide * system.stretch;
            out.push(at);
        }
        out
    }
    fn system_at(&self, tick: u64) -> Option<usize> {
        let bar = self.bars.partition_point(|b| b.ticks.start <= tick).max(1) - 1;
        let inside = tick < self.bars.get(bar)?.ticks.end;
        let found = self.systems.partition_point(|s| s.bars.end <= bar);
        inside.then_some(found)
    }
}
/// A system on the screen.
struct View<'a> {
    pages: &'a Pages,
    system: &'a System,
    edges: Vec<f32>,
    /// The upper left corner of its page.
    page: Pos2,
    zoom: f32,
}
impl View<'_> {
    fn spot(&self, x: f32, y: f32) -> Pos2 {
        self.page + vec2(x, y) * self.zoom
    }
    fn low(&self, stave: usize) -> f32 {
        self.system.top + stave as f32 * self.pages.staff
    }
    /// The place on the page of a part of a bar.
    fn across(&self, bar: usize, part: f32) -> f32 {
        let own = &self.pages.bars[bar];
        let left = self.edges[bar - self.system.bars.start] + own.lead;
        left + part * own.wide * self.system.stretch
    }
    fn x(&self, tick: u64) -> f32 {
        let bars = &self.pages.bars[self.system.bars.clone()];
        let n = bars.partition_point(|b| b.ticks.start <= tick);
        let Some(own) = n
            .checked_sub(1)
            .map(|n| &bars[n])
            .filter(|b| tick <= b.ticks.end)
        else {
            return if n == 0 { -1e6 } else { 1e6 };
        };
        let long = (own.ticks.end - own.ticks.start) as f32;
        let part = (tick - own.ticks.start) as f32 / long;
        self.spot(self.across(self.system.bars.start + n - 1, part), 0.)
            .x
    }
    fn tick(&self, x: f32) -> u64 {
        let x = (x - self.page.x) / self.zoom;
        let last = self.system.bars.len() - 1;
        let n = (self.edges.partition_point(|e| *e <= x).max(1) - 1).min(last);
        let bar = &self.pages.bars[self.system.bars.start + n];
        let wide = bar.wide * self.system.stretch;
        let part = ((x - self.edges[n] - bar.lead) / wide).clamp(0., 1.);
        let long = (bar.ticks.end - bar.ticks.start) as f64;
        // The end belongs to the next bar.
        let at = bar.ticks.start + (f64::from(part) * long).round() as u64;
        at.min(bar.ticks.end - 1)
    }
    fn area(&self) -> Rect {
        let low = self.low(self.pages.staves.len().max(1) - 1);
        Rect::from_min_max(
            self.spot(self.pages.margins[2], self.system.top - 9. * SPACE),
            self.spot(
                self.pages.size.x - self.pages.margins[3] / 2.,
                low + 5. * SPACE,
            ),
        )
    }
    /// How far this is above or below its staves.
    fn away(&self, y: f32) -> f32 {
        let last = self.low(self.pages.staves.len().max(1) - 1);
        let [top, low] = [self.system.top - 4. * SPACE, last].map(|y| self.spot(0., y).y);
        (top - y).max(y - low).max(0.)
    }
    /// The staff that this place is nearest to.
    fn stave(&self, y: f32) -> usize {
        let y = (y - self.page.y) / self.zoom;
        let n = ((y - self.system.top + 2. * SPACE) / self.pages.staff)
            .round()
            .max(0.) as usize;
        n.min(self.pages.staves.len().saturating_sub(1))
    }
    fn ruled(&self, stave: usize, heads: HashMap<Id, Pos2>) -> Ruled {
        let mut tracks = Vec::<Lines>::new();
        for (n, own) in self.pages.staves.iter().enumerate() {
            let line = (own.clef.lowest(), self.spot(0., self.low(n)).y);
            match tracks.last_mut().filter(|t| t.track == own.track) {
                Some(last) => last.lines.push(line),
                None => tracks.push(Lines {
                    track: own.track,
                    look: own.look,
                    lines: vec![line],
                }),
            }
        }
        let track = self.pages.staves[stave].track;
        let bars = &self.pages.bars[self.system.bars.clone()];
        Ruled {
            own: tracks.iter().position(|t| t.track == track).unwrap_or(0),
            tracks,
            keys: bars.iter().map(|b| (b.ticks.start, b.sharps)).collect(),
            half: SPACE * self.zoom / 2.,
            heads,
        }
    }
    fn ticks(&self) -> Range<u64> {
        let bars = &self.pages.bars[self.system.bars.clone()];
        bars[0].ticks.start..bars[bars.len() - 1].ticks.end
    }
    /// Draws all of it, and tells where the heads are.
    fn paint(&self, p: &egui::Painter, chosen: &BTreeSet<Id>) -> HashMap<Id, Pos2> {
        let (pages, system) = (self.pages, self.system);
        let space = SPACE * self.zoom;
        let pen = Pen {
            p,
            at: self.page,
            space,
            ink: INK,
        };
        let mut heads = HashMap::new();
        let thin = Stroke::new((0.12 * space).max(0.6), INK);
        let right = *self.edges.last().unwrap_or(&system.left);
        let first = system.bars.start;
        let names = if first == 0 { 64. } else { 0. };
        let before = pages.margins[2];
        let left = before + names;
        let count = pages.staves.len();
        for (s, stave) in pages.staves.iter().enumerate() {
            let low = self.low(s);
            for n in 0..5 {
                let y = low - n as f32 * SPACE;
                p.line_segment([self.spot(left, y), self.spot(right, y)], thin);
            }
            pen.to(self.spot(left + 0.5 * SPACE, low)).clef(stave.clef);
            let sharps =
                |bar: usize| notation::transposed(pages.bars[bar].sharps, stave.look.transpose);
            self.keys(
                &pen,
                stave.clef,
                (left + 3.6 * SPACE, low),
                sharps(first),
                0,
            );
            if first == 0 && !stave.name.is_empty() {
                let font = FontId::proportional(8. * self.zoom);
                let galley = p.layout(stave.name.clone(), font, INK, 58. * self.zoom);
                let at = self.spot(before, low - 2. * SPACE) - vec2(0., galley.size().y / 2.);
                p.galley(at, galley, INK);
            }
            // Where ties begin whose other end is still to come.
            let mut ties = HashMap::new();
            for bar in system.bars.clone() {
                let own = &pages.bars[bar];
                let mut x = self.edges[bar - first] + 0.8 * SPACE;
                if let Some(last) = bar.checked_sub(1).filter(|_| bar > first)
                    && pages.bars[last].sharps != own.sharps
                {
                    x = self.keys(&pen, stave.clef, (x, low), sharps(bar), sharps(last));
                }
                if bar == 0 || pages.bars[bar - 1].meter != own.meter {
                    let font = FontId::proportional(2.6 * space);
                    for (n, y) in [(u32::from(own.meter.0), 3.), (own.meter.1, 1.)] {
                        let at = self.spot(x + SPACE, low - y * SPACE);
                        p.text(at, Align2::CENTER_CENTER, n, font.clone(), INK);
                    }
                }
                if s == 0 {
                    let mut x = self.x(own.ticks.start);
                    let right = self.spot(self.edges[bar - first + 1], low).x;
                    let width = |label: &str| {
                        p.layout_no_wrap(label.to_owned(), FontId::proportional(1.65 * space), INK)
                            .size()
                            .x
                            + space * 0.5
                    };
                    let mut left = own
                        .chords
                        .iter()
                        .map(|(_, label)| width(label))
                        .sum::<f32>();
                    let scale = ((right - x) / left.max(1.)).clamp(0.01, 1.);
                    for (tick, label) in &own.chords {
                        // Stay at the tick whenever the rest of this bar still fits.
                        x = x.max(self.x(*tick).min(right - left * scale));
                        let at = pos2(x, self.spot(0., low - 6.8 * SPACE).y);
                        p.text(
                            at,
                            Align2::LEFT_TOP,
                            label,
                            FontId::proportional(1.65 * space * scale),
                            INK,
                        );
                        let used = width(label);
                        left -= used;
                        x += used * scale;
                    }
                }
                let voices = pages.engraved(stave, bar);
                for (n, pieces) in voices.iter().enumerate() {
                    let other = voices.get(1 - n).map(|v| (n == 0, v.as_slice()));
                    self.bar(
                        &pen,
                        (stave, low, bar),
                        (pieces, other),
                        chosen,
                        (&mut heads, &mut ties),
                    );
                }
                let end = self.edges[bar - first + 1];
                let closes = pages.seen.ended && bar + 1 == pages.bars.len();
                // The staves of a track belong together.
                let next = pages
                    .staves
                    .get(s + 1)
                    .is_some_and(|n| n.track == stave.track);
                let below = if next {
                    low + pages.staff - 4. * SPACE
                } else {
                    low
                };
                let line = |x: f32, wide: f32| {
                    let stroke = Stroke::new((wide * space).max(0.6), INK);
                    let y = low - 4. * SPACE;
                    p.line_segment([self.spot(x, y), self.spot(x, below)], stroke);
                };
                line(if closes { end - 0.7 * SPACE } else { end }, 0.14);
                if closes {
                    line(end - 0.2 * SPACE, 0.45);
                }
            }
        }
        if count > 0 {
            let top = self.spot(left, system.top - 4. * SPACE);
            p.line_segment([top, self.spot(left, self.low(count - 1))], thin);
            if first > 0 {
                let at = self.spot(left, system.top - 5.2 * SPACE);
                let font = FontId::proportional(7. * self.zoom);
                p.text(at, Align2::LEFT_BOTTOM, first + 1, font, INK);
            }
        }
        heads
    }
    /// A key signature, with naturals for what is left of the last one. Returns where it
    /// ends.
    fn keys(&self, pen: &Pen, clef: Clef, (mut x, low): (f32, f32), now: i32, last: i32) -> f32 {
        let lowest = clef.lowest();
        let mut sign = |n: usize, alter: i32, up: bool| {
            let step = notation::SHARPS[if up { n } else { 6 - n }] as i32;
            // From the space below the top line downwards.
            let highest = if up { lowest + 9 } else { lowest + 7 };
            let step = highest - (highest - step).rem_euclid(7);
            let y = low - (step - lowest) as f32 * SPACE / 2.;
            pen.to(self.spot(x, y)).sign(alter);
            x += SPACE;
        };
        let count = |sharps: i32| sharps.unsigned_abs() as usize;
        let kept = if now.signum() == last.signum() {
            count(now)
        } else {
            0
        };
        for n in kept..count(last) {
            sign(n, 0, last > 0);
        }
        for n in 0..count(now) {
            sign(n, now.signum(), now > 0);
        }
        x
    }
    fn bar(
        &self,
        pen: &Pen,
        (stave, low, bar): (&Stave, f32, usize),
        // With two voices, whether it is the first, and the other one. The stems of each
        // go their own way.
        (pieces, two): (&[Piece], Option<(bool, &[Piece])>),
        chosen: &BTreeSet<Id>,
        (heads, ties): (&mut HashMap<Id, Pos2>, &mut HashMap<usize, Pos2>),
    ) {
        let way = two.map(|t| t.0);
        let long = self.pages.bars[bar].time.long as f32;
        let lowest = stave.clef.lowest();
        let place = |step: i32| low - (step - lowest) as f32 * SPACE / 2.;
        let middle = lowest + 4;
        let x_of = |at: u32| self.across(bar, at as f32 / long);
        let ends = self.edges[bar - self.system.bars.start + 1];
        // Which way the stems of each go, together where they share a beam.
        let ways = pieces.iter().enumerate().map(|(n, piece)| {
            let own = pieces.iter().enumerate();
            let own = own.filter(|(i, p)| match piece.beam {
                Some(_) => p.beam == piece.beam,
                None => *i == n,
            });
            let steps = own.flat_map(|(_, p)| p.heads.iter().map(|h| h.step - middle));
            let far = steps.max_by_key(|s| s.abs()).unwrap_or(0);
            way.unwrap_or(far < 0)
        });
        let ways = ways.collect::<Vec<_>>();
        let mut stems = Vec::<(f32, f32, f32)>::new();
        for (piece, up) in pieces.iter().zip(&ways) {
            let up = *up;
            let mut x = x_of(piece.at);
            if piece.heads.is_empty() {
                stems.push((x, 0., 0.));
                let end = piece.at + piece.long;
                let beside = two.into_iter().flat_map(|t| t.1);
                let beside = beside.filter(|p| p.at < end && p.at + p.long > piece.at);
                let steps = beside.flat_map(|p| p.heads.iter().map(|h| place(h.step)));
                let mut y = low - 2. * SPACE;
                // Off the notes of the other voice. Where both rest, the first one tells it.
                match way {
                    Some(true) => y = steps.fold(y, |y, at| y.min(at - 2.5 * SPACE)),
                    Some(false) => match steps.reduce(f32::max) {
                        Some(at) => y = (y + 3. * SPACE).max(at + 2.5 * SPACE),
                        None => continue,
                    },
                    None => {}
                }
                let whole = pieces.len() == 1;
                let x = if whole {
                    (x + ends) / 2. - 1.6 * SPACE
                } else {
                    x
                };
                pen.to(self.spot(x, y)).rest(piece.base);
                if piece.dotted {
                    pen.to(self.spot(x, y)).dot((1.7, 0.5), 0.18);
                }
                continue;
            }
            let (first, last) = (piece.heads[0].step, piece.heads[piece.heads.len() - 1].step);
            // Heads that would meet stand beside each other, from the stem on.
            let columns = columns(piece);
            let widest = |all: &[f32]| all.iter().copied().fold(0., f32::max);
            let far = widest(&columns);
            let (mut before, mut behind) = if up { (0., far) } else { (far, 0.) };
            let base = x;
            let mate = two.and_then(|(_, other)| other.iter().find(|p| p.at == piece.at));
            let signs = sign_columns(piece.heads.iter().chain(mate.iter().flat_map(|m| &m.heads)));
            if let Some(mate) = mate.filter(|m| !m.heads.is_empty()) {
                let other = widest(&self::columns(mate));
                let near =
                    |h: &notation::Head| mate.heads.iter().any(|o| (o.step - h.step).abs() < 2);
                // The second voice gives way with all of its columns.
                if piece.heads.iter().any(near) {
                    let aside = far + other + (HEAD_WIDE + 0.1) * SPACE;
                    before = 0.;
                    match up {
                        true => behind = aside,
                        false => x += aside,
                    }
                } else {
                    before = if up { other } else { far };
                }
            }
            // Lines above and below the staff.
            let under = first..lowest - 1;
            let over = lowest + 9..=last;
            for step in under.chain(over).filter(|s| (s - lowest) % 2 == 0) {
                let own = pen.to(self.spot(x, place(step)));
                own.line((-0.35, 0.), (HEAD_WIDE + 0.35, 0.), 0.12);
            }
            for (head, column) in piece.heads.iter().zip(columns) {
                let shift = if up { column } else { -column };
                let twins = stave.twins.get(&head.id).into_iter().flatten();
                let ids = twins.chain([&head.id]).map(|id| (stave.track, *id));
                let on = ids.clone().any(|id| chosen.contains(&id));
                let ink = if on { CHOSEN } else { INK };
                let at = self.spot(x + shift, place(head.step));
                let own = Pen { at, ink, ..*pen };
                own.head(piece.base, PAPER);
                if !head.tied {
                    heads.extend(ids.map(|id| (id, at)));
                }
                if let Some(alter) = head.sign {
                    let column = signs[&head.id];
                    let x = base - before - (1.25 + 1.05 * column as f32) * SPACE;
                    own.to(self.spot(x, place(head.step))).sign(alter);
                }
                if piece.dotted {
                    let on_line = (head.step - lowest) % 2 == 0;
                    let y = if on_line { 0.5 } else { 0. };
                    own.to(self.spot(x + behind, place(head.step)))
                        .dot((HEAD_WIDE + 0.5, y), 0.18);
                }
                // A tie goes from head to head, or over the edge of the system.
                let beside = |by: f32| self.spot(x + shift + by * SPACE, place(head.step));
                let first = piece.at == 0 && bar == self.system.bars.start;
                let begins = ties.remove(&head.id).or(first.then(|| beside(-1.6)));
                if let Some(from) = begins.filter(|_| head.tied) {
                    own.to(from).tie(beside(-0.1), !up);
                }
                if head.tie {
                    let from = beside(HEAD_WIDE + 0.1);
                    let over = (piece.at + piece.long) as f32 >= long;
                    if over && bar + 1 == self.system.bars.end {
                        let to = self.spot(ends - 0.1 * SPACE, place(head.step));
                        own.to(from).tie(to, !up);
                    } else {
                        ties.insert(head.id, from);
                    }
                }
            }
            let (near, far) = match up {
                true => (place(first), place(last) - 3.5 * SPACE),
                false => (place(last), place(first) + 3.5 * SPACE),
            };
            let x = if up {
                x + (HEAD_WIDE - 0.07) * SPACE
            } else {
                x + 0.07 * SPACE
            };
            stems.push((x, near, far));
        }
        let mut n = 0;
        while n < pieces.len() {
            let piece = &pieces[n];
            let up = ways[n];
            let count = match piece.beam {
                Some(own) => pieces[n..]
                    .iter()
                    .take_while(|p| p.beam == Some(own))
                    .count(),
                None => 1,
            };
            let group = n..n + count;
            if piece.beam.is_some() {
                let own = &stems[group.clone()];
                let (a, b) = (own[0], own[count - 1]);
                let across = (b.0 - a.0).max(1.);
                let slope = ((b.2 - a.2) / across).clamp(-SPACE / across, SPACE / across);
                // Every stem is as long as it has to be.
                let offs = own.iter().map(|s| s.2 - (s.0 - a.0) * slope);
                let base = match up {
                    true => offs.fold(f32::MAX, f32::min),
                    false => offs.fold(f32::MIN, f32::max),
                };
                let line = |x: f32| base + (x - a.0) * slope;
                for s in &mut stems[group.clone()] {
                    s.2 = line(s.0);
                }
                let way = if up { 0.75 } else { -0.75 } * SPACE;
                for level in 0..4 {
                    for i in group.clone() {
                        if beams(pieces[i].base) <= level {
                            continue;
                        }
                        let x = stems[i].0;
                        let joins = |j: usize| group.contains(&j) && beams(pieces[j].base) > level;
                        let to = if joins(i + 1) {
                            stems[i + 1].0
                        } else if i > group.start && joins(i - 1) {
                            continue;
                        } else if i + 1 < group.end {
                            x + 1.1 * SPACE
                        } else {
                            x - 1.1 * SPACE
                        };
                        let y = |x: f32| line(x) + level as f32 * way;
                        let thick = if up { 0.5 } else { -0.5 } * SPACE;
                        let corners = [
                            (x, y(x)),
                            (to, y(to)),
                            (to, y(to) + thick),
                            (x, y(x) + thick),
                        ];
                        let points = corners.map(|(x, y)| self.spot(x, y)).to_vec();
                        let shape = egui::Shape::convex_polygon(points, INK, Stroke::NONE);
                        pen.p.add(shape);
                    }
                }
            }
            for i in group.clone() {
                let ((x, near, far), piece) = (stems[i], &pieces[i]);
                if piece.heads.is_empty() || piece.base < 2 {
                    continue;
                }
                let stroke = Stroke::new((0.13 * pen.space).max(0.6), INK);
                let ends = [self.spot(x, near), self.spot(x, far)];
                pen.p.line_segment(ends, stroke);
                if piece.beam.is_none() {
                    pen.to(self.spot(x, far)).flags(piece.base, up);
                }
            }
            n += count;
        }
        // A bracket with its number over each group of three.
        let mut threes = BTreeMap::<u32, (f32, f32, f32)>::new();
        for (piece, stem) in pieces.iter().zip(&stems) {
            let Some(group) = piece.tuplet else { continue };
            let (x, top) = (x_of(piece.at), low - 4. * SPACE);
            let y = match piece.heads.is_empty() {
                true => top,
                false => stem.1.min(stem.2).min(top),
            };
            let own = threes.entry(group).or_insert((x, x, y));
            *own = (own.0, x + HEAD_WIDE * SPACE, own.2.min(y));
        }
        for (from, to, y) in threes.into_values() {
            let (y, middle) = (y - 1.4 * SPACE, (from + to) / 2.);
            let stroke = Stroke::new((0.1 * pen.space).max(0.6), INK);
            let line = |a: (f32, f32), b: (f32, f32)| {
                let ends = [self.spot(a.0, a.1), self.spot(b.0, b.1)];
                pen.p.line_segment(ends, stroke);
            };
            for (end, way) in [(from, -1.), (to, 1.)] {
                line((end, y), (middle + way * 0.7 * SPACE, y));
                line((end, y), (end, y + 0.6 * SPACE));
            }
            let font = FontId::proportional(1.6 * pen.space);
            let at = self.spot(middle, y);
            pen.p.text(at, Align2::CENTER_CENTER, 3, font, INK);
        }
    }
}

impl Studio {
    /// Shows a track in the Score Editor.
    pub(super) fn open_score_editor(&mut self, track: usize) {
        let known = |d: &Session| d.tracks.get(track).is_some_and(|t| t.midi.is_some());
        if !self.doc.as_ref().is_some_and(known) {
            self.status = "Error · Choose a MIDI or instrument track first.".into();
            return;
        }
        if let Some(ed) = self.editors.open.iter_mut().find(|e| e.score) {
            ed.shown.insert(track);
            return;
        }
        let mut ed = Editor::new(self.editors.fresh_id(), track);
        ed.target = false;
        ed.score = true;
        ed.sheet = Some(Box::default());
        self.editors.open.push(ed);
    }
    fn notation_of(&self, track: usize) -> Look {
        let track = self.doc.as_ref().and_then(|d| d.tracks.get(track));
        track.map_or_else(Look::default, |t| t.props.notation)
    }
    /// The pages, in place of the rows of a MIDI Editor. `menu` fills the one that a
    /// right-click opens.
    pub(super) fn score_body(
        &mut self,
        ui: &mut egui::Ui,
        area: Rect,
        ed: &mut Editor,
        menu: &mut dyn FnMut(&mut egui::Ui, &mut Editor),
    ) {
        let Some(mut sheet) = ed.sheet.take() else {
            return;
        };
        let bar = area.with_max_y(area.top() + 24.);
        self.score_bar(ui, bar, ed, &mut sheet);
        let area = area.with_min_y(bar.bottom());
        let did = self.score_pages(ui, area, ed, &mut sheet, menu);
        for left in self.obey(&mut ed.hand, Some(ed.id), did) {
            let by = match left {
                Did::Magnify(_, true) => 1.25,
                Did::Magnify(_, false) => 0.8,
                Did::Frame(_, y) => (area.height() / (y.end - y.start).max(20.)).clamp(1., 4.),
                _ => 1.,
            };
            ed.magnify(by);
        }
        if std::mem::take(&mut sheet.export) {
            self.export_score(&sheet.pages);
        }
        let [setup, print] = std::mem::take(&mut sheet.asks);
        if let Some(doc) = self.doc.as_ref().filter(|_| setup) {
            sheet.draft = Some(Draft::Setup(doc.grouping.score.clone()));
        }
        if print {
            sheet.print = self.ask_print(ui.ctx(), &sheet.pages);
        }
        self.score_draft(ui.ctx(), &mut sheet);
        self.print_score(ui.ctx(), &mut sheet);
        ed.sheet = Some(sheet);
    }
    fn score_bar(&mut self, ui: &mut egui::Ui, bar: Rect, ed: &mut Editor, sheet: &mut Sheet) {
        ui.painter().rect_filled(bar, 0., PANEL);
        let mut inner = ui.new_child(egui::UiBuilder::new().max_rect(bar.shrink2(vec2(6., 2.))));
        inner.horizontal_centered(|ui| {
            sheet.asks[0] |= ui.button("Score Setup…").clicked();
            let track = ed.pencil.first().or(ed.shown.first()).copied();
            let settings = Button::new("Track Settings…");
            if ui.add_enabled(track.is_some(), settings).clicked() {
                sheet.draft = track.map(|t| Draft::Track(t, self.notation_of(t)));
            }
            ui.checkbox(&mut sheet.ended, "Double Bar");
            let export = Button::new("Export MusicXML…");
            sheet.export = ui.add_enabled(!ed.shown.is_empty(), export).clicked();
            let print = key_table::button(ui, "Print Score…", "Ctrl+P");
            sheet.asks[1] |= ui.add_enabled(!ed.shown.is_empty(), print).clicked();
            ui.separator();
            for (name, by) in [("−", 0.8), ("+", 1.25)] {
                let press = ui.button(name);
                if press.on_hover_text("Zoom").clicked() {
                    ed.magnify(by);
                }
            }
            let words = format!("{:.0}% · {} page(s)", ed.scale() * 100., sheet.pages.count);
            ui.label(RichText::new(words).size(11.).color(LABEL));
            if sheet.pages.smaller {
                let told = RichText::new("made smaller to fit the pages").size(11.);
                ui.label(told.color(RED));
            }
            if let Some(told) = sheet.pages.rounded() {
                let told = RichText::new(told).size(11.).color(RED);
                ui.add(egui::Label::new(told).truncate());
            }
        });
    }
    fn score_pages(
        &self,
        ui: &mut egui::Ui,
        area: Rect,
        ed: &mut Editor,
        sheet: &mut Sheet,
        menu: &mut dyn FnMut(&mut egui::Ui, &mut Editor),
    ) -> Vec<Did> {
        let mut did = Vec::new();
        let Some(doc) = &self.doc else { return did };
        let shown = ed.shown.iter().copied().collect::<Vec<_>>();
        if shown.is_empty() {
            sheet.pages = Arc::default();
            let words = "Show a track in the list to see its notes.";
            text(ui, area.center(), Align2::CENTER_CENTER, 12., LABEL, words);
            return did;
        }
        let looks = shown
            .iter()
            .map(|t| (doc.tracks[*t].props.notation, doc.tracks[*t].name.clone()));
        let seen = Seen {
            looks: looks.collect(),
            shown: shown.clone(),
            setup: doc.grouping.score.clone(),
            ended: sheet.ended,
        };
        let known = sheet.meters.take().filter(|m| m.fits(doc));
        let meters = &*sheet
            .meters
            .insert(known.unwrap_or_else(|| rulers::Meters::read(doc)));
        let bars = Bars::over(doc, &self.score, meters);
        if !sheet.pages.fits(doc, &seen) {
            sheet.pages = Arc::new(Pages::new(doc, &self.score, &bars, seen));
        }
        let zoom = ed.scale() * sheet.pages.scale;
        let now = self.editors.insertion(self.shown_place(), &bars);
        let playing = self.playback.is_some() && !self.paused;
        let system = sheet.pages.system_at(now);
        let follows = playing && ed.follows() && system != sheet.played;
        sheet.played = system.filter(|_| playing);
        let (pages, asks, owner) = (&*sheet.pages, &mut sheet.asks, &mut sheet.owner);
        let step = pages.size.y * zoom + GAP;
        let whole = vec2(
            pages.size.x * zoom + 2. * GAP,
            pages.count as f32 * step + GAP,
        );
        let mut inner = ui.new_child(egui::UiBuilder::new().max_rect(area));
        inner.set_clip_rect(area.intersect(ui.clip_rect()));
        inner.painter().rect_filled(area, 0., BG);
        let scroll = egui::ScrollArea::both()
            .id_salt("score")
            .auto_shrink(false)
            .scroll_source(egui::scroll_area::ScrollSource {
                drag: false,
                ..Default::default()
            });
        scroll.show(&mut inner, |ui| {
            let size = whole.max(area.size() - vec2(16., 16.));
            let (all, press) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());
            let seen = ui.clip_rect();
            let p = ui.painter_at(seen);
            let left = all.left() + ((size.x - pages.size.x * zoom) / 2.).max(GAP);
            let corner = |page: usize| pos2(left, all.top() + GAP + page as f32 * step);
            for page in 0..pages.count {
                let paper = Rect::from_min_size(corner(page), pages.size * zoom);
                if !paper.intersects(seen) {
                    continue;
                }
                pages.paper(&p, corner(page), page, zoom / pages.scale);
            }
            let views = pages.systems.iter().map(|system| View {
                pages,
                system,
                edges: vec![],
                page: corner(system.page),
                zoom,
            });
            let (origin, pointer) =
                ui.input(|i| (i.pointer.press_origin(), i.pointer.latest_pos()));
            // A drag stays with the system that it began on.
            let hand = origin.filter(|_| ed.hand.dragging() || press.is_pointer_button_down_on());
            let hand = hand.or(pointer).filter(|p| seen.contains(*p));
            ed.hover = None;
            let holds = ed.hand.dragging()
                || press.is_pointer_button_down_on()
                || press.clicked()
                || press.drag_stopped();
            if !holds || owner.is_none() || ui.input(|i| i.pointer.any_pressed()) {
                // Where systems are close, the one whose staves are nearest has it.
                let near = hand.into_iter().flat_map(|at| {
                    let all = views.clone().enumerate();
                    all.filter(move |v| v.1.area().y_range().contains(at.y))
                        .map(move |(n, v)| (n, v.away(at.y)))
                });
                let near = near.min_by(|a, b| a.1.total_cmp(&b.1));
                *owner = near.map(|n| n.0);
            }
            for (n, mut view) in views.enumerate() {
                let place = view.area();
                let own = *owner == Some(n);
                if follows && system == Some(n) {
                    ui.scroll_to_rect(place, Some(egui::Align::Center));
                }
                if !place.intersects(seen) && !own {
                    continue;
                }
                view.edges = pages.edges(view.system);
                let heads = view.paint(&p, &ed.hand.chosen);
                if system == Some(n) {
                    let line = Stroke::new(1.5_f32, C::from_rgb(214, 48, 48));
                    let low = view.low(pages.staves.len().max(1) - 1);
                    let ys =
                        [view.system.top - 5. * SPACE, low + SPACE].map(|y| view.spot(0., y).y);
                    p.vline(view.x(now), ys[0]..=ys[1], line);
                }
                let Some(at) = hand.filter(|_| own) else {
                    continue;
                };
                let stave = view.stave(at.y);
                let rows = Rows {
                    keys: vec![],
                    high: SPACE * zoom,
                    top: 0.,
                    staff: Some(Box::new(view.ruled(stave, heads))),
                };
                let track = pages.staves[stave].track;
                let (grid, gridded) = (ed.grid, ed.mode == tools::Mode::Grid);
                let nearest = |t: u64| grid.snap(t, &bars);
                let pane = Pane {
                    doc,
                    score: &self.score,
                    bars: &bars,
                    area: place.intersect(seen),
                    rows: &rows,
                    x: &|tick| view.x(tick),
                    tick: &|x| view.tick(x),
                    tracks: &shown,
                    pencil: &[track],
                    kit: ed.kit,
                    shape: ed.shape,
                    snap: gridded.then_some(&nearest),
                    room: Some(view.ticks()),
                    line: &|t| {
                        let edges = grid.edges(&(t..=t), &bars).unwrap_or_default();
                        edges.get(1).map_or(u64::MAX, |l| *l)
                    },
                    length: ed.entry.length(Some(grid)),
                    velocity: ed.entry.velocity,
                };
                if let Some(at) = pointer.filter(|p| place.contains(*p)) {
                    let tick = view.tick(at.x);
                    ed.hover = Some((tick, pane.key(at.y, tick)));
                }
                let spot = ed.mode == tools::Mode::Spot;
                did.extend(ed.hand.touch(ui, &press, &pane, spot));
            }
            egui::Popup::context_menu(&press).show(|ui| {
                for (ask, name) in asks.iter_mut().zip(["Score Setup…", "Print Score…"]) {
                    if ui.button(name).clicked() {
                        *ask = true;
                        ui.close();
                    }
                }
                ui.separator();
                menu(ui, ed);
            });
        });
        did
    }
    fn score_draft(&mut self, ctx: &egui::Context, sheet: &mut Sheet) {
        let Some(mut draft) = sheet.draft.take() else {
            return;
        };
        let mut answer = None;
        egui::Modal::new("score settings".into()).show(ctx, |ui| {
            ui.set_width(330.);
            match &mut draft {
                Draft::Setup(own) => {
                    ui.strong("Score Setup");
                    egui::Grid::new("score setup").show(ui, |ui| {
                        for (name, value) in
                            [("Title:", &mut own.title), ("Composer:", &mut own.composer)]
                        {
                            let label = ui.label(name);
                            let edit = egui::TextEdit::singleline(value).char_limit(200);
                            ui.add(edit).labelled_by(label.id);
                            ui.end_row();
                        }
                        ui.label("Page Size:");
                        ui.horizontal(|ui| {
                            for (name, long, a4) in [
                                ("Letter", None, false),
                                ("Legal", Some(Long::Legal), false),
                                ("Tabloid", Some(Long::Tabloid), false),
                                ("A4", None, true),
                            ] {
                                if skin::radio(ui, own.page().0 == name, name).clicked() {
                                    (own.long, own.a4) = (long, a4);
                                }
                            }
                        });
                        ui.end_row();
                        ui.label("Orientation:");
                        ui.horizontal(|ui| {
                            skin::radio_value(ui, &mut own.landscape, false, "Portrait");
                            skin::radio_value(ui, &mut own.landscape, true, "Landscape");
                        });
                        ui.end_row();
                        spacing_rows(ui, &mut own.spacing);
                    });
                }
                Draft::Track(track, own) => {
                    ui.strong("Notation Display Track Settings");
                    let tracks = self.doc.iter().flat_map(|d| d.tracks.iter().enumerate());
                    let tracks = tracks.filter(|t| t.1.midi.is_some());
                    let tracks = tracks.map(|(n, t)| (n, t.name.clone())).collect::<Vec<_>>();
                    let was = *track;
                    let name = tracks.iter().find(|t| t.0 == was).map_or("", |t| &t.1);
                    egui::ComboBox::from_label("Track")
                        .selected_text(name)
                        .show_ui(ui, |ui| {
                            for (n, name) in &tracks {
                                ui.selectable_value(track, *n, name);
                            }
                        });
                    if *track != was {
                        *own = self.notation_of(*track);
                    }
                    look_rows(ui, own);
                }
            }
            ui.horizontal(|ui| {
                for (name, yes) in [("Cancel", false), ("OK", true)] {
                    if ui.button(name).clicked() {
                        answer = Some(yes);
                    }
                }
            });
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                answer = Some(false);
            }
        });
        match answer {
            None => sheet.draft = Some(draft),
            Some(false) => {}
            Some(true) => {
                let done = match draft {
                    Draft::Setup(own) => self.arrange("Changed the Score Setup", |doc| {
                        doc.grouping.score = own;
                        Ok(())
                    }),
                    Draft::Track(track, own) => {
                        self.arrange("Changed how a track is notated", |doc| {
                            let track = doc.tracks.get_mut(track).ok_or("the track is gone")?;
                            track.props.notation = own;
                            Ok(())
                        })
                    }
                };
                if let Err(e) = done {
                    self.status = format!("Error · {e}");
                }
            }
        }
    }
    fn export_score(&mut self, pages: &Pages) {
        if pages.cut {
            self.status =
                format!("Error · A score has up to {MOST_BARS} bars, and this session has more.");
            return;
        }
        let Some(path) = FileDialog::new()
            .add_filter("MusicXML", &["musicxml"])
            .set_file_name("Score.musicxml")
            .save_file()
        else {
            return;
        };
        let xml = pages.music_xml();
        self.status = match std::fs::write(&path, xml) {
            Ok(()) => match pages.rounded() {
                Some(told) => format!("Exported {} · {told}", path.display()),
                None => format!("Exported {}", path.display()),
            },
            Err(e) => format!("Error · {}: {e}", path.display()),
        };
    }
}
/// How far each head of a chord stands beside the stem.
fn columns(piece: &Piece) -> Vec<f32> {
    let mut taken = [-100; 6];
    let columns = piece.heads.iter().map(|head| {
        let free = taken.iter().position(|s| head.step - *s > 1);
        let column = free.unwrap_or(0);
        taken[column] = head.step;
        column as f32 * HEAD_WIDE * SPACE
    });
    columns.collect()
}
/// The column of each sign of a chord, where it meets none of the others.
fn sign_columns<'a>(heads: impl Iterator<Item = &'a notation::Head>) -> HashMap<usize, usize> {
    let mut signed = heads.filter(|h| h.sign.is_some()).collect::<Vec<_>>();
    signed.sort_by_key(|h| (h.step, h.key));
    let (mut out, mut columns) = (HashMap::new(), Vec::<i32>::new());
    for head in signed {
        // From the lowest up, the last one of a column is the nearest.
        let free = columns.iter().position(|s| head.step - *s >= 6);
        let column = free.unwrap_or(columns.len());
        columns.resize(columns.len().max(column + 1), 0);
        columns[column] = head.step;
        out.insert(head.id, column);
    }
    out
}
fn spacing_rows(ui: &mut egui::Ui, own: &mut Spacing) {
    let (unit, each) = match own.millimeters {
        true => (" mm", 72. / 25.4),
        false => (" in", 72.),
    };
    let entry = |ui: &mut egui::Ui, value: &mut u32, range: &Range<f32>| {
        let mut shown = f64::from(*value) / 100. / each;
        let range = f64::from(range.start) / each..=f64::from(range.end) / each;
        let (speed, digits) = if unit == " mm" { (0.1, 1) } else { (0.01, 2) };
        let drag = egui::DragValue::new(&mut shown).range(range).speed(speed);
        let press = ui.add(drag.fixed_decimals(digits).suffix(unit));
        if press.changed() {
            *value = (shown * each * 100.).round() as u32;
        }
        press
    };
    for (name, value, range) in [
        ("Staff Size:", &mut own.staff, STAFF_SIZE),
        ("Between Staves:", &mut own.staves, APART),
        ("Between Systems:", &mut own.systems, APART),
        ("Below Title and Composer:", &mut own.title, APART),
    ] {
        let label = ui.label(name);
        entry(ui, value, &range).labelled_by(label.id);
        ui.end_row();
    }
    ui.label("Page Margins:");
    egui::Grid::new("margins").show(ui, |ui| {
        let names = ["Top", "Bottom", "Left", "Right"];
        for (n, (name, value)) in names.into_iter().zip(&mut own.margins).enumerate() {
            let label = ui.label(name);
            entry(ui, value, &MARGINS).labelled_by(label.id);
            if n % 2 == 1 {
                ui.end_row();
            }
        }
    });
    ui.end_row();
    ui.label("Units:");
    ui.horizontal(|ui| {
        skin::radio_value(ui, &mut own.millimeters, false, "Inches");
        skin::radio_value(ui, &mut own.millimeters, true, "Millimeters");
    });
    ui.end_row();
}
fn look_rows(ui: &mut egui::Ui, own: &mut Look) {
    egui::ComboBox::from_label("Clef")
        .selected_text(
            Clef::ALL
                .iter()
                .find(|c| c.0 == own.clef)
                .map_or("", |c| c.1),
        )
        .show_ui(ui, |ui| {
            for (clef, name) in Clef::ALL {
                ui.selectable_value(&mut own.clef, clef, name);
            }
        });
    // The key that an instrument sounds when it reads C, and whole octaves.
    const KEYS: [&str; 12] = [
        "C", "B", "B♭", "A", "A♭", "G", "F♯", "F", "E", "E♭", "D", "D♭",
    ];
    let (mut octave, mut key) = (own.transpose.div_euclid(12), own.transpose.rem_euclid(12));
    egui::ComboBox::from_label("Display Transposition, Key")
        .selected_text(KEYS[key as usize])
        .show_ui(ui, |ui| {
            for (n, name) in KEYS.iter().enumerate() {
                ui.selectable_value(&mut key, n as i8, *name);
            }
        });
    ui.add(egui::Slider::new(&mut octave, -3..=3).text("Octave"));
    own.transpose = octave.clamp(-3, 3) * 12 + key;
    let grid = Value {
        triplet: own.triplet,
        ..Value::new(own.part)
    };
    egui::ComboBox::from_label("Display Quantization")
        .selected_text(grid.name())
        .show_ui(ui, |ui| {
            for part in [4, 8, 16, 32, 64] {
                for triplet in [false, true] {
                    // There is no shorter triplet than of 32nd notes.
                    if part == 64 && triplet {
                        continue;
                    }
                    let one = Value {
                        triplet,
                        ..Value::new(part)
                    };
                    let on = (own.part, own.triplet) == (part, triplet);
                    if ui.selectable_label(on, one.name()).clicked() {
                        (own.part, own.triplet) = (part, triplet);
                    }
                }
            }
        });
    ui.add_enabled_ui(!own.triplet && own.part >= 8, |ui| {
        ui.checkbox(&mut own.straighten, "Straighten Swing");
    });
    ui.checkbox(&mut own.overlap, "Allow Note Overlap");
    ui.add_enabled_ui(own.clef == Clef::Grand, |ui| {
        ui.checkbox(&mut own.auto_split, "Automatic Split Point");
        ui.horizontal(|ui| {
            ui.add(egui::DragValue::new(&mut own.split).range(0..=127));
            let name = roll::key_name(own.split, false);
            let label = if own.auto_split {
                "Fallback"
            } else {
                "Split Point"
            };
            ui.label(format!("{label} · {name}"));
        });
    });
}
