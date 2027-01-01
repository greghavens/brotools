//! What new tracks have that the format or this writer has no words for, in the nearest
//! form that it has. What gets lost on the way is named. Nothing here keeps a whole
//! track out of the file.
use super::levels;
use brotools_engine::{Clip, FadeShape, Fades, MAX_CLIP_GAIN, Pan, Track, inspect_wav};
use std::{
    cmp::{Ordering, Reverse},
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

/// Both channels of its recording are heard, or it has one for each side.
fn is_wide(clip: &Clip, home: &Path) -> bool {
    clip.right.is_some() || clip.props.channel.is_none() && two(clip, home)
}
fn two(clip: &Clip, home: &Path) -> bool {
    inspect_wav(&home.join(&clip.media)).is_ok_and(|(s, _)| s.channels == 2)
}
/// A track without a pan plays its recordings as they are, or with a balance. Here it
/// gets a pan that sounds the same. Nothing that a stereo one has sounds like a balance,
/// so that is lost, and true is given back.
pub(super) fn place(t: &mut Track, home: &Path, center: f32) -> bool {
    if t.pan.is_some() {
        return false;
    }
    let balance = std::mem::take(&mut t.balance);
    let stereo = t.clips.iter().any(|c| is_wide(c, home));
    t.pan = Some(Pan {
        left: if stereo { -1. } else { 0. },
        right: stereo.then_some(1.),
        center,
    });
    if stereo {
        return balance != 0.;
    }
    // A balance makes one side quieter, and a pan makes the other one louder as well.
    // The place is where both are as far apart, and the fader does the rest.
    let bend = f64::from(center) / (20. * 0.5f64.log10());
    let far = (1. - f64::from(balance).abs()).powf(1. / bend);
    let part = (1. - far) / (1. + far);
    let at = part.asin() / std::f64::consts::FRAC_PI_2;
    if let Some(pan) = &mut t.pan {
        pan.left = (at as f32).copysign(balance);
    }
    t.gain *= ((1. + part) / 2.).powf(-bend) as f32;
    false
}

/// What was lost, by what the user is told. Most of it is counted.
#[derive(Default)]
struct Losses(BTreeMap<&'static str, usize>);
impl Losses {
    fn add(&mut self, what: &'static str) {
        *self.0.entry(what).or_default() += 1;
    }
}
const CURVES: &str = "fades with a curve, which are straight there";
const HALVES: &str = "fades that were cut in two, which are left out";
const SHORTER: &str = "fades that run into each other, which are shorter there";
const OVERLAPS: &str = "overlaps without a crossfade, where one clip ends and the next begins";
const SIDES: &str = "clips with one channel of a stereo recording, which are left out";
const WIDE: &str = "stereo clips on a mono track, which are left out";
const EMPTY: &str = "clips that are silent behind a fade, which are left out";
const RIGHTS: &str = "right sides of clips on a mono track, where they are not heard";
const TURNED: &str = "clips with inverted polarity, which is not inverted there";
const LOUD: &str = "clips above +36 dB, which are as loud as that there";
const QUIET: &str = "clips below −100 dB, which are silent there";
const LINES: &str = "clip gain lines, whose clips stay at the average level";
const GAINS: &str = "clips with another gain than the rest, which have the same there";
const NAMES: &str = "names of clips";
const LOCKS: &str = "locked clips, which are open there";
const SYNCS: &str = "sync points";
const GROUPS: &str = "clips in clip groups, which are on their own there";
const BYPASSED: &str = "clips with bypassed clip gain, which have none there";
const WARPS: &str = "stretched clips, which cannot be stretched anew there";
const LIVE: &str =
    "clips that are stretched in real time. Choose Rendered Processing for their tracks first";

/// A clip with the lengths of its fades. Those are straight, and all of them is in the clip.
#[derive(Clone)]
struct Piece {
    clip: Clip,
    fade_in: u64,
    fade_out: u64,
    /// The fade in is one half of a crossfade with the piece ahead.
    joined: bool,
}
impl Piece {
    fn of(mut clip: Clip, lost: &mut Losses) -> Option<Self> {
        let (mut fade_in, mut fade_out) = (0, 0);
        if let Some(f) = clip.fades.take() {
            let end = clip.offset.checked_add(clip.frames)?;
            let rises = f.fade_in > 0 && f.first.saturating_add(f.fade_in) > clip.offset;
            let falls = f.fade_out > 0 && f.end.saturating_sub(f.fade_out) < end;
            // Nothing is heard outside of them.
            let from = if rises {
                f.first.max(clip.offset)
            } else {
                clip.offset
            };
            let to = if falls { f.end.min(end) } else { end };
            if to <= from {
                lost.add(EMPTY);
                return None;
            }
            clip.start += from - clip.offset;
            (clip.offset, clip.frames) = (from, to - from);
            for (there, whole, length, shape, out) in [
                (rises, f.first == from, f.fade_in, f.in_shape, &mut fade_in),
                (falls, f.end == to, f.fade_out, f.out_shape, &mut fade_out),
            ] {
                match (there, whole) {
                    (false, _) => continue,
                    (true, false) => lost.add(HALVES),
                    (true, true) => {
                        *out = length;
                        if shape != FadeShape::Linear {
                            lost.add(CURVES);
                        }
                    }
                }
            }
            if fade_in.saturating_add(fade_out) > clip.frames {
                fade_in = fade_in.min(clip.frames);
                fade_out = clip.frames - fade_in;
                lost.add(SHORTER);
            }
        }
        (clip.frames > 0).then_some(Self {
            clip,
            fade_in,
            fade_out,
            joined: false,
        })
    }
    fn start(&self) -> u64 {
        self.clip.start
    }
    fn end(&self) -> u64 {
        self.clip.start + self.clip.frames
    }
    /// Clips of one layer are heard together, so one that is silent between these can
    /// give way there.
    fn sounds(&self, from: u64, to: u64) -> bool {
        let clip = &self.clip;
        let place = |at: u64| at - clip.start + clip.offset;
        let heard = || clip.props.line.is_empty() || average(clip, place(from), place(to)) != 0.;
        !clip.muted && clip.gain != 0. && heard()
    }
    /// The part between these, without the fades that are not whole in there.
    fn part(&self, from: u64, to: u64) -> Option<Self> {
        let (from, to) = (from.max(self.start()), to.min(self.end()));
        let mut out = self.clone();
        out.clip.frames = to.checked_sub(from).filter(|f| *f > 0)?;
        (out.clip.start, out.clip.offset) = (from, self.clip.offset + (from - self.start()));
        if from != self.start() || self.fade_in > out.clip.frames {
            (out.fade_in, out.joined) = (0, false);
        }
        if to != self.end() || self.fade_out > out.clip.frames - out.fade_in {
            out.fade_out = 0;
        }
        Some(out)
    }
    fn done(mut self) -> Clip {
        let clip = &mut self.clip;
        clip.props.layer = 0;
        clip.fades = (self.fade_in > 0 || self.fade_out > 0).then_some(Fades {
            in_shape: FadeShape::Linear,
            out_shape: FadeShape::Linear,
            first: clip.offset,
            end: clip.offset + clip.frames,
            fade_in: self.fade_in,
            fade_out: self.fade_out,
        });
        self.clip
    }
}

/// A playlist of the format plays one clip at a time, and two in a crossfade. What lies
/// under higher layers is gone already.
fn apart(all: Vec<Piece>, lost: &mut Losses) -> Vec<Piece> {
    // The longer one of two that start together is the first.
    let mut next = BTreeMap::new();
    let mut count = 0;
    let mut wait = |next: &mut BTreeMap<_, Piece>, p: Option<Piece>| {
        count += 1;
        next.extend(p.map(|p| ((p.start(), Reverse(p.end()), count), p)));
    };
    all.into_iter().for_each(|p| wait(&mut next, Some(p)));
    let mut out = Vec::<Piece>::new();
    while let Some((_, mut clip)) = next.pop_first() {
        let Some(last) = out.pop_if(|l| l.end() > clip.start()) else {
            out.push(clip);
            continue;
        };
        let shared = last.end() - clip.start();
        if (last.fade_out, clip.fade_in) == (shared, shared) && last.end() <= clip.end() {
            clip.joined = true;
            out.extend([last, clip]);
            continue;
        }
        lost.add(OVERLAPS);
        let (from, to) = (clip.start(), last.end().min(clip.end()));
        let inside = last.end() > clip.end() || last.start() == clip.start();
        let at = match last.sounds(from, to).cmp(&clip.sounds(from, to)) {
            Ordering::Greater => last.end(),
            Ordering::Equal if !inside => clip.start() + shared / 2,
            _ => clip.start(),
        };
        // A crossfade that is there already stays whole.
        let least = last.start() + if last.joined { last.fade_in } else { 0 };
        let at = at.max(least);
        if at >= clip.end() {
            out.push(last);
            continue;
        }
        wait(&mut next, last.part(clip.end(), u64::MAX));
        wait(&mut next, clip.part(at, u64::MAX));
        out.extend(last.part(0, at));
    }
    out
}

/// The average of the line of a clip between two frames of the recording, from the sum of
/// each of its pieces.
fn average(clip: &Clip, from: u64, to: u64) -> f32 {
    let line = &clip.props.line;
    let mut sum = 0.;
    for n in 0..=line.len() {
        // Ahead of the first point and behind the last one it stays as it is there.
        let a = &line[n.saturating_sub(1)];
        let b = line.get(n);
        let begin = if n == 0 { 0 } else { a.frame }.max(from);
        let end = b.map_or(u64::MAX, |b| b.frame).min(to);
        if begin >= end {
            continue;
        }
        let level = |at: u64| match b.filter(|_| n > 0 && !a.step) {
            Some(b) => {
                let part = (at - a.frame) as f64 / (b.frame - a.frame) as f64;
                f64::from(a.gain) + f64::from(b.gain - a.gain) * part
            }
            None => a.gain.into(),
        };
        sum += (level(begin) + level(end - 1)) / 2. * (end - begin) as f64;
    }
    (sum / (to - from) as f64) as f32
}

/// The gain that the file can have. Zero is silence, and there is no other way to say that.
fn level(clip: &mut Clip, lost: &mut Losses) {
    if clip.gain < 0. {
        clip.gain = -clip.gain;
        lost.add(TURNED);
    }
    if clip.gain > MAX_CLIP_GAIN {
        // Some of these are only 36 dB with their rounding.
        if clip.gain > MAX_CLIP_GAIN * 1.0001 {
            lost.add(LOUD);
        }
        clip.gain = MAX_CLIP_GAIN;
    }
    if levels::kept(clip.gain).is_none() {
        if clip.gain > 0. {
            lost.add(QUIET);
        }
        (clip.gain, clip.muted) = (1., true);
    }
}

/// The clips as the file can have them. Files take no new clip gain lines, and some take
/// no clip gain. So a track that was refused once or twice gives these up as well.
pub(super) fn clips(track: &mut Track, home: &Path, refusals: u8) -> Vec<String> {
    let mut lost = Losses::default();
    let wide = track.pan.is_some_and(|p| p.right.is_some());
    let mut all = Vec::new();
    let parts = track.audible_parts();
    for (mut clip, parts) in std::mem::take(&mut track.clips).into_iter().zip(parts) {
        if clip.props.effects.take().is_some() {
            lost.add("Clip Effects settings and processing, which should be rendered first");
        }
        if clip.props.warp.iter().any(|w| w.live.is_some()) {
            lost.add(LIVE);
            continue;
        }
        if clip.props.channel.is_some() && two(&clip, home) {
            lost.add(SIDES);
            continue;
        }
        clip.props.channel = None;
        if !wide {
            // Only the left input of such a track is heard.
            if clip.right.take().is_some() {
                lost.add(RIGHTS);
            }
            if two(&clip, home) {
                lost.add(WIDE);
                continue;
            }
        }
        let props = &mut clip.props;
        let grouped = !std::mem::take(&mut props.groups).is_empty();
        props.ungrouped.clear();
        let lock = std::mem::take(&mut props.lock);
        for (what, had) in [
            (NAMES, props.name.take().is_some()),
            (LOCKS, lock.edit || lock.time),
            (SYNCS, props.sync.take().is_some()),
            (GROUPS, grouped),
            (BYPASSED, props.bypassed.take().is_some()),
            (WARPS, props.warp.take().is_some()),
        ] {
            if had {
                lost.add(what);
            }
        }
        if parts.iter().map(|p| p.end - p.start).sum::<u64>() < clip.frames {
            lost.add(OVERLAPS);
        }
        for part in parts {
            let mut clip = clip.clone();
            clip.offset += part.start - clip.start;
            (clip.start, clip.frames) = (part.start, part.end - part.start);
            all.extend(Piece::of(clip, &mut lost));
        }
    }
    let mut all = apart(all, &mut lost);
    for clip in all.iter_mut().map(|p| &mut p.clip) {
        if refusals > 0 && !clip.props.line.is_empty() {
            clip.gain *= average(clip, clip.offset, clip.offset + clip.frames);
            clip.props.line = Default::default();
            lost.add(LINES);
        }
        level(clip, &mut lost);
    }
    if refusals > 1 {
        // The fader takes the gain that is heard for the longest time.
        let mut times = BTreeMap::<u32, u64>::new();
        for clip in all.iter().map(|p| &p.clip).filter(|c| !c.muted) {
            *times.entry(clip.gain.to_bits()).or_default() += clip.frames;
        }
        let most = times.iter().max_by_key(|t| t.1);
        let gain = most.map_or(1., |t| f32::from_bits(*t.0));
        track.gain *= gain;
        for clip in all.iter_mut().map(|p| &mut p.clip) {
            if std::mem::replace(&mut clip.gain, 1.) != gain && !clip.muted {
                lost.add(GAINS);
            }
        }
    }
    track.clips = all.into_iter().map(Piece::done).collect();
    let lines = lost.0.into_iter();
    lines.map(|(what, n)| format!("{what} ({n})")).collect()
}

/// A name that the file can have and no other track does.
pub(super) fn name(own: &str, longest: usize, taken: &mut BTreeSet<String>) -> String {
    let plain = own.replace(char::is_control, " ");
    let plain = match plain.trim().is_empty() {
        true => "Audio",
        false => &plain,
    };
    let fit = |end: &str| {
        let most = plain.floor_char_boundary(longest - end.len());
        format!("{}{end}", &plain[..most])
    };
    let others = (2..).map(|n| fit(&format!(" {n}")));
    let mut all = std::iter::once(fit("")).chain(others);
    let name = all.find(|n| !taken.contains(n)).unwrap_or_default();
    taken.insert(name.clone());
    name
}
