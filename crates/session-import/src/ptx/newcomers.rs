//! Tracks that the opened file does not have. A save first gives them empty places
//! behind all others, and then writes them like tracks that were always there.
//!
//! Every save starts from the file as it was opened, so it makes the places again.
//! A number tells which track is which until the file is opened again.
use super::{
    Assembled, Before, Document, Earlier, Place, add, assemble,
    clips::uncolored,
    desk,
    links::STRAY,
    mixer::{Kind, Strip},
    names,
    notice::{Notice, What},
    numbers,
    original::Rewritten,
    recordings::{self, Budget},
    save::{self, Origin, origin},
    settle_paths, simple, write_edits,
};
use brotools_engine::{Result, Session, Track, sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

/// Numbers of such tracks lie beyond all places in a file, and clear of the mark for
/// tracks that a file does not have.
const NEW: u64 = 1 << 62;
/// The track, and the sides of a stereo one.
const PARTS: u64 = 4;
/// Each one takes a copy of a track and several readings of the whole file.
/// The index of blocks of an export could not take more than 86.
const MOST: usize = 80;
/// Tracks with the right width that are tried in turn.
const MODELS: usize = 3;
/// Attempts with fewer and fewer of the tracks. Then only those stay that an earlier
/// save wrote.
const ROUNDS: usize = 8;
/// How often a track can give up more of what it has.
const GIVES: u8 = 3;
fn more(bare: &BTreeMap<usize, u8>, at: usize) -> bool {
    bare.get(&at).is_none_or(|n| *n < GIVES)
}

fn number(of: u64, part: u64) -> u64 {
    NEW | (of * PARTS + part)
}
/// Which new track this is, if a save gave it a number.
fn known(origin: Option<u64>) -> Option<(u64, u64)> {
    let origin = origin.filter(|o| o & (NEW | STRAY) == NEW)? & !NEW;
    Some((origin / PARTS, origin % PARTS))
}
/// Whether a save has put this track into a file that did not have it.
pub(super) fn is_new(track: &Track) -> bool {
    known(track.origin).is_some()
}
/// The identifier of the track in the file. The opened file and the number make it,
/// so it stays the same when other new tracks go.
fn seed(raw: &str, of: u64) -> String {
    sha256(format!("{raw} track {of}").as_bytes())
}
/// The first number that is free. `next` is what is known from earlier saves.
fn free(next: u64, sessions: &[&Session]) -> u64 {
    let tracks = sessions.iter().flat_map(|s| &s.tracks);
    let used = tracks.filter_map(|t| known(t.origin)).map(|k| k.0 + 1);
    used.max().unwrap_or(0).max(next)
}
/// An audio track that has no place in the opened file.
fn comes(track: &Track) -> bool {
    let props = &track.props;
    let sounds = !track.routing.auxiliary && track.midi.is_none() && !track.is_master();
    let audio = sounds && props.vca.is_none() && props.folder.is_none();
    // A playlist that is not showing belongs to its track, and is named as such.
    audio && !props.aside && track.origin.is_none_or(|o| o & (NEW | STRAY) != 0)
}

const TAKE: &str = "it is linked with other tracks as a side or a playlist";
const MODEL: &str = "no track in the file with the same width and output can be its model. Giving it the output of the other tracks can help";
const OTHERS: &str = "the file has alternate playlists";
const WRONG: &str = "the track numbers in the mixer strips of the file look wrong";
const CONTENTS: &str = "its name or its clips cannot be written";
const FULL: &str = "one save cannot add more than 80 tracks";
const LAYOUT: &str = "the file has an unknown layout";

struct Want {
    /// Its place in the session.
    at: usize,
    of: u64,
    /// An earlier save put it into the file.
    saved: bool,
}
/// A place that was made for one.
struct Made {
    at: usize,
    of: u64,
    saved: bool,
    /// What the track is in the longer file, and its sides if it is stereo.
    main: u64,
    sides: Option<[u64; 2]>,
}
impl Made {
    /// Origins in the longer file with the numbers that stand for them.
    fn pairs(&self) -> Vec<(u64, u64)> {
        let sides = self.sides.into_iter().flatten().zip(1..);
        let all = [(self.main, 0)].into_iter().chain(sides);
        all.map(|(o, part)| (o, number(self.of, part))).collect()
    }
}

fn width(track: &Track) -> std::result::Result<usize, &'static str> {
    // The main lane of a track with playlists stands for the track.
    if track.take.is_some()
        && track
            .props
            .playlist
            .is_none_or(|_| track.take.is_some_and(|t| t.lane != 0 || t.side != 0))
    {
        return Err(TAKE);
    }
    Ok(1 + usize::from(track.pan.is_some_and(|p| p.right.is_some())))
}
/// Keep the output names of the generated document reserved.
fn clear_destinations(doc: &Document, now: &Session) -> bool {
    let Ok(Some(mixer)) = &doc.mixer else {
        return false;
    };
    let paths = mixer
        .strips
        .iter()
        .filter_map(|s| s.main.as_ref())
        .flat_map(|feed| &feed.to)
        .collect::<Vec<_>>();
    !paths.is_empty()
        && now.tracks.iter().all(|t| {
            !paths
                .iter()
                .any(|path| t.name.trim().eq_ignore_ascii_case(&path.name))
        })
}

/// The session with its new tracks in a form that the file can have, and what they lose
/// by that. Those in `bare` were refused so often, and give up
/// more.
fn prepared(
    now: &Session,
    doc: &Document,
    known: &BTreeSet<&Path>,
    wants: &[Want],
    bare: &BTreeMap<usize, u8>,
    project: &Path,
    direct_mono: bool,
) -> Result<(Session, Vec<Notice>)> {
    let home = project.parent().unwrap_or(Path::new(""));
    let mut out = now.clone();
    settle_paths(&mut out, project);
    let mut lost = Vec::new();
    let coming = wants.iter().map(|w| w.at).collect::<BTreeSet<_>>();
    // On a retry or a partial layout return to unique names. Every
    // duplicate must pass names::rename after its channel and strip exist
    // and then reopen at its own origin with its own clips.
    let share = direct_mono
        && bare.is_empty()
        && coming.len() == now.tracks.len()
        && coming.len() <= MOST
        && clear_destinations(doc, now);
    let others = now.tracks.iter().enumerate();
    let others = others.filter(|(n, _)| !coming.contains(n));
    let mut taken = others.map(|(_, t)| t.name.clone()).collect::<BTreeSet<_>>();
    // Reserve each usable spelling once before assigning suffixes. If a
    // second "Lead" comes before "Lead 2", only the duplicate needs a change.
    let mut reserved = BTreeSet::new();
    for &at in &coming {
        let name = &now.tracks[at].name;
        if name.len() <= names::LONGEST && taken.insert(name.clone()) {
            reserved.insert(name.as_str());
        }
    }
    let mut files = BTreeMap::new();
    for &at in &coming {
        let track = &mut out.tracks[at];
        let refusals = bare.get(&at).copied().unwrap_or(0);
        if refusals > 0 {
            // Its name can be that of a track that the file still has.
            let strips = doc.mixer.iter().flatten().flat_map(|m| &m.strips);
            for strip in strips {
                reserved.remove(strip.name.as_str());
                taken.insert(strip.name.clone());
            }
            let mut all = std::mem::take(&mut track.clips);
            let mut kept = Ok(());
            all.retain(|clip| {
                let whys = clip.files().map(|(media, _)| {
                    if known.contains(media) {
                        return Ok(None);
                    }
                    let file = media.file_name().unwrap_or_default().to_string_lossy();
                    let first = files.entry(file.to_lowercase()).or_insert(media.to_owned());
                    let listed = |m: &super::document::Media| m.name.eq_ignore_ascii_case(&file);
                    if first != media || doc.media.iter().any(listed) {
                        return Ok(Some("the session has another recording of that name"));
                    }
                    recordings::refusal(media, home, doc.rate)
                });
                match whys.collect::<Result<Vec<_>>>() {
                    Ok(whys) => match whys.into_iter().flatten().next() {
                        None => true,
                        Some(why) => {
                            let title = clip.title();
                            let what = format!("clip {title}, {why}");
                            lost.push(Notice::detail(at, &track.name, what));
                            false
                        }
                    },
                    Err(e) => {
                        kept = Err(e);
                        true
                    }
                }
            });
            kept?;
            track.clips = all;
        }
        if simple::place(track, home, now.pan_depth.decibels()) {
            lost.push(Notice::detail(at, &track.name, "balance"));
        }
        let less = simple::clips(track, home, refusals).into_iter();
        lost.extend(less.map(|what| Notice::detail(at, &track.name, what)));
        if track.gain < 0. {
            track.gain = -track.gain;
            lost.push(Notice::detail(at, &track.name, "inverted polarity"));
        }
        if save::tenths(track.gain).is_none() {
            let loud = track.gain > 1.;
            track.gain = if loud { desk::level(save::LOUDEST) } else { 0. };
            let what = match loud {
                true => "volume above 12 dB",
                false => "volume below −144 dB, which is silence there",
            };
            lost.push(Notice::detail(at, &track.name, what));
        }
        if share
            && reserved.contains(track.name.as_str())
            && !track.name.trim().is_empty()
            && !track.name.contains(char::is_control)
        {
            continue;
        }
        if reserved.remove(track.name.as_str()) {
            taken.remove(&track.name);
        }
        let name = simple::name(&track.name, names::LONGEST, &mut taken);
        if name != track.name {
            let what = format!("name, which is {name} there");
            lost.push(Notice::detail(at, &track.name, what));
            track.name = name;
        }
    }
    Ok((out, lost))
}
/// The strips that a new track can start from. They have no part that would have to be
/// taken out without knowing how.
/// Nothing that a new track could not have, but for what it gets of its own.
fn plain_props(t: &Track) -> bool {
    let mut props = (*t.props).clone();
    props.comments.clear();
    props.comments_unread = false;
    props.file_color = None;
    props.within = None;
    props.groups.clear();
    props == Default::default()
}
fn models(
    doc: &Document,
    before: &Assembled,
    now: &Session,
    new: &Track,
    width: usize,
) -> Vec<usize> {
    let Ok(Some(mixer)) = &doc.mixer else {
        return vec![];
    };
    // The track it plays into can have another name by now.
    let leads = |to: &String| {
        let there = now
            .tracks
            .iter()
            .find(|t| t.routing.auxiliary && t.name == *to);
        let old = there.and_then(|t| save::find(&before.session.tracks, t.origin?));
        old.map_or_else(|| to.clone(), |t| t.name.clone())
    };
    let output = new.routing.output.as_ref().map(leads);
    let still = |strip: &Strip| {
        strip.main.as_ref().is_some_and(|m| {
            let lanes = [&m.volumes, &m.mutes, &m.lefts, &m.rights];
            m.own.is_some() && !lanes.iter().any(|l| l.moves())
        })
    };
    let audio = mixer.strips.iter().enumerate();
    let audio = audio
        .filter(|(_, s)| s.kind == Kind::Audio)
        .zip(&doc.tracks);
    let fits = audio.filter(|((n, strip), row)| {
        let home = before.homes.iter().find(|h| h.strip == *n);
        let old = home.and_then(|h| save::find(&before.session.tracks, h.origin));
        let plain = old.is_some_and(|t| {
            let sides = t.pan.map(|p| 1 + usize::from(p.right.is_some()));
            sides == Some(width)
                && t.routing.output == output
                && t.routing.sends.is_empty()
                && plain_props(t)
        });
        plain
            && home.is_some_and(|h| h.pans)
            && row.channels.len() == width
            && strip.active
            && strip.input.is_none()
            && strip.sends.is_empty()
            && still(strip)
    });
    fits.map(|((n, _), _)| n).take(MODELS).collect()
}

/// The file with places for these tracks, and why some have none.
struct Longer {
    bytes: Vec<u8>,
    made: Vec<Made>,
    /// By place in the session.
    refused: BTreeMap<usize, &'static str>,
}
fn longer(
    raw: &[u8],
    before: &Assembled,
    doc: &Document,
    now: &Session,
    wants: &[Want],
) -> Result<Longer> {
    let mut out = Longer {
        bytes: raw.to_vec(),
        made: vec![],
        refused: BTreeMap::new(),
    };
    if wants.is_empty() {
        return Ok(out);
    }
    let strips = match &doc.mixer {
        Ok(Some(mixer)) => &mixer.strips[..],
        _ => &[],
    };
    let audio = strips.iter().filter(|s| s.kind == Kind::Audio).count();
    let bar = match numbers::state(raw, doc) {
        _ if strips.is_empty() => Some(LAYOUT),
        _ if audio != doc.tracks.len() => Some(OTHERS),
        numbers::State::Fine => None,
        _ => Some(WRONG),
    };
    let opened = sha256(raw);
    for want in wants {
        let track = &now.tracks[want.at];
        let full = (out.made.len() >= MOST).then_some(FULL);
        let wide = match (width(track), bar.or(full)) {
            (_, Some(why)) | (Err(why), None) => {
                out.refused.insert(want.at, why);
                continue;
            }
            (Ok(wide), None) => wide,
        };
        let here = Document::decode(&out.bytes)?;
        let mut why = MODEL;
        for model in models(doc, before, now, track, wide) {
            let own = seed(&opened, want.of);
            match add::placed(&out.bytes, &here, model, &own, now) {
                Ok(bytes) => {
                    let strip = here.mixer.iter().flatten().map(|m| m.strips.len()).sum();
                    let first = here.tracks.iter().map(|t| t.channels.len()).sum::<usize>();
                    let sides = [first, first + 1].map(|n| origin(Origin::Audio, n));
                    let stereo = wide == 2;
                    out.made.push(Made {
                        at: want.at,
                        of: want.of,
                        saved: want.saved,
                        main: match stereo {
                            true => origin(Origin::Strip, strip),
                            false => sides[0],
                        },
                        sides: stereo.then_some(sides),
                    });
                    out.bytes = bytes;
                    why = "";
                    break;
                }
                Err(e) if e.to_string() == add::MARKER => {
                    why = add::MARKER;
                    break;
                }
                Err(_) => why = LAYOUT,
            }
        }
        if !why.is_empty() {
            out.refused.insert(want.at, why);
        }
    }
    Ok(out)
}
/// The session with these new tracks at their places, and what they have that a first
/// save leaves out. The others have no place.
fn at_places(
    now: &Session,
    made: &[Made],
    bare: &BTreeMap<usize, u8>,
    still: &BTreeSet<(usize, usize)>,
) -> (Session, Vec<Notice>) {
    let mut user = now.clone();
    let mut left = Vec::new();
    user.tracks
        .iter_mut()
        .filter(|t| comes(t))
        .for_each(|t| t.origin = None);
    for one in made {
        let track = &mut user.tracks[one.at];
        track.origin = Some(one.main);
        // Moves go along, unless the track was refused with the simplest clips.
        let plain = !more(bare, one.at);
        let goes = [0, 1, 2].map(|lane| plain || still.contains(&(one.at, lane)));
        for (what, has) in [
            (
                "volume automation",
                goes[0] && !track.gain_points.is_empty(),
            ),
            ("pan automation", goes[1] && !track.pan_points.is_empty()),
            ("mute automation", goes[2] && !track.mute_points.is_empty()),
            ("plug-ins", !track.inserts.is_empty()),
            ("sends", !track.routing.sends.is_empty()),
        ] {
            if has {
                left.push(Notice::detail(one.at, &track.name, what));
            }
        }
        if goes[0] {
            track.gain_points = Default::default();
        }
        if goes[1] {
            track.pan_points = Default::default();
        }
        if goes[2] {
            track.mute_points = Default::default();
        }
        track.inserts.clear();
        track.routing.sends.clear();
    }
    (user, left)
}
/// The lanes of these tracks that move, by place and kind, with the longest first.
fn longest(now: &Session, made: &[Made]) -> Vec<(usize, usize)> {
    let lanes = made.iter().flat_map(|m| {
        let t = &now.tracks[m.at];
        let all = [t.gain_points.len(), t.pan_points.len(), t.mute_points.len()];
        let all = all.into_iter().enumerate().filter(|l| l.1 > 0);
        all.map(|(lane, points)| (points, (m.at, lane)))
    });
    let mut lanes = lanes.collect::<Vec<_>>();
    lanes.sort_unstable_by(|a, b| b.cmp(a));
    lanes.into_iter().map(|l| l.1).collect()
}
/// What an earlier save wrote, with the places that its new tracks have this time.
/// Those that are gone since are in no list any more.
fn last_at_places(last: &Session, made: &[Made]) -> Session {
    let places = made.iter().flat_map(Made::pairs).map(|(o, n)| (n, o));
    let places = places.collect::<BTreeMap<_, _>>();
    let groups = made.iter().filter_map(|m| Some((m.of, m.sides?[0])));
    let groups = groups.collect::<BTreeMap<_, _>>();
    let mut last = last.clone();
    last.tracks.retain_mut(|track| {
        let Some((of, _)) = known(track.origin) else {
            return true;
        };
        // The sides are numbered by the place of the left one.
        if let (Some(take), Some(left)) = (&mut track.take, groups.get(&of)) {
            take.group = (left / PARTS) as u32 + 1;
        }
        track.origin = track.origin.and_then(|o| places.get(&o).copied());
        track.origin.is_some()
    });
    last
}

/// The document `raw` with the edits in `now`, and any it could not take.
pub(crate) fn save_all(
    raw: &[u8],
    folder: &Path,
    chosen: bool,
    project: &Path,
    now: &Session,
    earlier: Earlier,
) -> Result<Rewritten> {
    let mut out = save_each(raw, folder, chosen, project, now, earlier)?;
    out.missing = out.notices.iter().map(Notice::to_string).collect();
    Ok(out)
}
fn save_each(
    raw: &[u8],
    folder: &Path,
    chosen: bool,
    project: &Path,
    now: &Session,
    earlier: Earlier,
) -> Result<Rewritten> {
    let budget = Budget::new();
    let earlier = Earlier {
        budget: Some(&budget),
        ..earlier
    };
    let before_it = match earlier.last {
        Before::Known(last) => vec![now, last],
        _ => vec![now],
    };
    let old = before_it.iter().flat_map(|s| &s.tracks);
    if !old.into_iter().any(|t| known(t.origin).is_some()) && !now.tracks.iter().any(comes) {
        return write_edits(raw, folder, chosen, project, now, earlier);
    }
    let doc = Document::decode(raw)?.read_before(earlier.bare);
    let before = assemble(&doc, folder, chosen, Place::Keep(project))?;
    // Tracks that an earlier save wrote are in the file it left.
    let ids = match earlier.last {
        Before::File(disk) => match Document::decode(disk)?.mixer {
            Ok(Some(mixer)) => mixer.strips.iter().map(|s| s.id).collect(),
            _ => BTreeSet::new(),
        },
        _ => BTreeSet::new(),
    };
    let opened = sha256(raw);
    let there = |of: u64| match earlier.last {
        Before::Known(last) => last.tracks.iter().any(|t| known(t.origin) == Some((of, 0))),
        Before::File(_) => ids.contains(&add::identifier(&seed(&opened, of))),
        Before::Nothing => false,
    };
    let mut next = free(earlier.next, &before_it);
    let mut used = BTreeSet::new();
    let mut wants = Vec::new();
    for (at, track) in now.tracks.iter().enumerate().filter(|(_, t)| comes(t)) {
        let own = known(track.origin).filter(|k| k.1 == 0).map(|k| k.0);
        let of = own.filter(|of| used.insert(*of)).unwrap_or_else(|| {
            next += 1;
            next - 1
        });
        let saved = there(of);
        wants.push(Want { at, of, saved });
    }
    // One that is another kind of track by now has no place.
    let other = |t: &&Track| known(t.origin).is_some_and(|k| k.1 == 0 && there(k.0)) && !comes(t);
    if let Some(track) = now.tracks.iter().find(other) {
        return Err(format!(
            "nothing was saved. {} is in the file as an audio track and is none any more. Undo that, or save as a Bro Tools session",
            track.name
        )
        .into());
    }
    // Those that are in the file already come first if there is a limit.
    wants.sort_by_key(|w| !w.saved);
    let mut refused = BTreeMap::new();
    let clips = before.session.tracks.iter().flat_map(|t| &t.clips);
    let listed = clips.flat_map(|c| c.files()).map(|f| f.0);
    let listed = listed.collect::<BTreeSet<_>>();
    let mut bare = BTreeMap::<usize, u8>::new();
    // Lanes that are too long for the rest of the mixer to open with them.
    let mut still = BTreeSet::new();
    for round in 1.. {
        wants.retain(|w| !refused.contains_key(&w.at));
        let (ready, less) = prepared(
            now,
            &doc,
            &listed,
            &wants,
            &bare,
            project,
            earlier.direct_mono,
        )?;
        let long = longer(raw, &before, &doc, &ready, &wants)?;
        refused.extend(long.refused);
        // What an earlier save wrote must not go with this one.
        if let Some(one) = wants
            .iter()
            .find(|w| w.saved && refused.contains_key(&w.at))
        {
            return Err(format!(
                "nothing was saved. {} is in the file and cannot be written as it is now, because {}. Undo what was changed on it, or save as a Bro Tools session",
                now.tracks[one.at].name, refused[&one.at]
            )
            .into());
        }
        let made = long.made;
        let new = made.iter().filter(|m| !m.saved).map(|m| m.at);
        let new = new.collect::<Vec<_>>();
        let (session, left) = at_places(&ready, &made, &bare, &still);
        let last = match earlier.last {
            Before::Known(last) => Some(last_at_places(last, &made)),
            _ => None,
        };
        let same = Earlier {
            last: last.as_ref().map_or(earlier.last, Before::Known),
            ..earlier
        };
        let mut out = match write_edits(&long.bytes, folder, chosen, project, &session, same) {
            Ok(out) => out,
            // Something the new tracks need can be the reason.
            Err(_) if new.iter().any(|at| more(&bare, *at)) => {
                new.iter().for_each(|at| *bare.entry(*at).or_default() += 1);
                continue;
            }
            Err(_) if !new.is_empty() => {
                refused.extend(new.into_iter().map(|at| (at, CONTENTS)));
                continue;
            }
            Err(e) => return Err(e),
        };
        // Opening leaves the whole mixer out if it has too much in it.
        let opens = || -> Result<bool> {
            let file = Document::decode(&out.bytes)?;
            let file = assemble(&file, folder, chosen, Place::Keep(project))?;
            Ok(!file.homes.is_empty())
        };
        if !made.is_empty() && !opens()? {
            let lanes = longest(&ready, &made);
            if still.len() >= lanes.len() {
                return Err("nothing was saved, as the mixer would not open again".into());
            }
            // Twice as many each time, so that few attempts are needed.
            let count = (2 * still.len()).max(1);
            still = lanes.into_iter().take(count).collect();
            continue;
        }
        // A track without its own clips is not the user's.
        let right = |one: &Made| {
            let own = &ready.tracks[one.at];
            save::find(&out.reopened.tracks, one.main).is_some_and(|t| {
                t.name == own.name && save::same_clips(&uncolored(&own.clips), &uncolored(&t.clips))
            })
        };
        let tried = |m: &&Made| !m.saved || more(&bare, m.at);
        let bad = made.iter().filter(tried).filter(|m| !right(m));
        let bad = bad.map(|m| m.at).collect::<Vec<_>>();
        if bad.iter().any(|at| more(&bare, *at)) {
            bad.iter().for_each(|at| *bare.entry(*at).or_default() += 1);
            continue;
        }
        if !bad.is_empty() {
            let bad = if round < ROUNDS { bad } else { new };
            refused.extend(bad.into_iter().map(|at| (at, CONTENTS)));
            continue;
        }
        let numbers = made
            .iter()
            .flat_map(Made::pairs)
            .collect::<BTreeMap<_, _>>();
        for session in [&mut out.reopened, &mut out.parted] {
            for own in session.tracks.iter_mut().filter_map(|t| t.origin.as_mut()) {
                *own = numbers.get(own).copied().unwrap_or(*own);
            }
        }
        out.numbers = made.iter().map(|m| (m.at, number(m.of, 0))).collect();
        out.next = next;
        let places = made
            .iter()
            .flat_map(|m| m.pairs().into_iter().map(|p| (p.0, m.at)));
        let places = places.collect::<BTreeMap<_, _>>();
        for owner in out.notices.iter_mut().filter_map(|n| n.owner.as_mut()) {
            owner.at = owner.origin.and_then(|o| places.get(&o).copied());
        }
        let reasons = out.notices.split_off(out.edits);
        out.notices.extend(less);
        out.notices.extend(left);
        out.edits = out.notices.len();
        out.notices.extend(reasons);
        out.notices.extend(refused.iter().map(|(at, why)| {
            let why = What::Refused((*why).into());
            Notice::of(*at, &now.tracks[*at].name, why)
        }));
        return Ok(out);
    }
    Err("the new tracks need too many attempts".into())
}

/// The final file has shed the template strips. Every repeated label
/// must still belong to its intended row, even with identical clips.
pub(super) fn verify_mono(seed_file: &str, out: &Rewritten, opened: &Session) -> Result<()> {
    let fail = "the tracks sharing a name could not be identified on reopening";
    let expected = out.reopened.tracks.iter().map(|t| &t.name);
    if !expected.eq(opened.tracks.iter().map(|t| &t.name)) {
        return Err(fail.into());
    }
    let mut labels = BTreeSet::new();
    if opened.tracks.iter().all(|t| labels.insert(&t.name)) {
        return Ok(());
    }
    let doc = Document::decode(&out.bytes)?;
    let Ok(Some(mixer)) = &doc.mixer else {
        return Err(fail.into());
    };
    let len = opened.tracks.len();
    if mixer.strips.len() != len
        || doc.tracks.len() != len
        || out.numbers.len() != len
        || !desk::matches(mixer, &doc)
    {
        return Err(fail.into());
    }
    let mut ids = BTreeSet::new();
    let mut first = 0;
    for (at, track) in opened.tracks.iter().enumerate() {
        let (row, own) = out.numbers[at];
        let Some((of, 0)) = known(Some(own)) else {
            return Err(fail.into());
        };
        let strip = &mixer.strips[at];
        // Interleaved stereo joins onto its strip, consuming both
        // audio origins. Mono stays at the cumulative channel index.
        let channels = &doc.tracks[at].channels;
        let expected = match channels.len() {
            1 if strip.mono => origin(Origin::Audio, first),
            2 if !strip.mono
                && opened
                    .tracks
                    .iter()
                    .filter(|t| t.name == track.name)
                    .count()
                    == 1 =>
            {
                origin(Origin::Strip, at)
            }
            _ => return Err(fail.into()),
        };
        if row != at
            || track.origin != Some(expected)
            || width(track) != Ok(channels.len())
            || strip.kind != Kind::Audio
            || strip.name != track.name
            || strip.id == [0; 8]
            || !ids.insert(strip.id)
            || strip.id != add::identifier(&seed(seed_file, of))
            || channels.iter().enumerate().any(|(side, &list)| {
                list != first + side || doc.playlists.get(list).is_none_or(|p| p.name != track.name)
            })
            || save::find(&out.reopened.tracks, own).is_none_or(|t| {
                t.name != track.name
                    || width(t) != Ok(channels.len())
                    || t.routing != track.routing
                    || t.mute != track.mute
                    || t.props.comments != track.props.comments
                    || !save::same_clips(&t.clips, &track.clips)
            })
        {
            return Err(fail.into());
        }
        first += channels.len();
    }
    if first != doc.playlists.len() {
        return Err(fail.into());
    }
    Ok(())
}

/// Where numbered tracks are in the file that a save of `raw` left. Opened again, that
/// file has them like all others.
pub(super) fn places(raw: &[u8], session: &Session, file: &Document) -> BTreeMap<u64, u64> {
    let mut out = BTreeMap::new();
    let Ok(Some(mixer)) = &file.mixer else {
        return out;
    };
    let opened = sha256(raw);
    let tracks = session.tracks.iter().filter_map(|t| t.origin);
    for (own, (of, part)) in tracks.filter_map(|o| Some((o, known(Some(o))?))) {
        let id = add::identifier(&seed(&opened, of));
        let Some(strip) = mixer.strips.iter().position(|s| s.id == id) else {
            continue;
        };
        let ahead = mixer.strips[..strip].iter();
        let row = ahead.filter(|s| s.kind == Kind::Audio).count();
        let Some(track) = file.tracks.get(row) else {
            continue;
        };
        let first = file.tracks[..row].iter().map(|t| t.channels.len());
        let first = first.sum::<usize>();
        let place = match (part, track.channels.len()) {
            (0, 1) => origin(Origin::Audio, first),
            (0, _) => origin(Origin::Strip, strip),
            (side, _) => origin(Origin::Audio, first + side as usize - 1),
        };
        out.insert(own, place);
    }
    out
}
