//! The playlists of audio tracks, through the public API.
use brotools_engine::{
    Attribute, Bounce, Clip, Clips, Commit, CommitSource, Duplicate, Fades, GainPoint, Group,
    History, Input, MediaPool, Place, Realign, Reserved, Result, Session, Take, Track, Watch,
    audiosuite::{AudioSuite, Progress, Target},
    plugins::Insert,
};
use std::{collections::BTreeSet, path::PathBuf};

const LONG: u64 = 2_000;

fn clip(media: &str, start: u64, offset: u64, frames: u64) -> Clip {
    Clip {
        muted: false,
        sha256: None,
        media: media.into(),
        right: None,
        start,
        offset,
        frames,
        gain: 1.,
        fades: None,
        props: Default::default(),
    }
}
fn track(name: &str, clips: Vec<Clip>) -> Track {
    let mut track = Track::auxiliary(name.into());
    track.routing.auxiliary = false;
    track.clips = clips;
    track
}
struct Bench {
    dir: tempfile::TempDir,
    path: PathBuf,
    pool: MediaPool,
    doc: Session,
}
/// Kick, Snare, a linked pair called Two, and a Bus.
fn bench() -> Result<Bench> {
    let dir = tempfile::tempdir()?;
    for (name, by) in [("K.wav", 1.), ("S.wav", -0.5)] {
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 48_000,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        };
        let mut writer = hound::WavWriter::create(dir.path().join(name), spec)?;
        for n in 0..LONG {
            writer.write_sample((n + 1) as f32 / 65_536. * by)?;
        }
        writer.finalize()?;
    }
    let side = |name: &str, media: &str, side: u8| {
        let mut track = track(name, vec![clip(media, 40, 5, 300)]);
        track.balance = [-1., 1.][usize::from(side) - 1];
        track.take = Some(Take {
            group: 7,
            lane: 0,
            side,
        });
        track
    };
    let mut kick = clip("K.wav", 0, 0, 600);
    kick.fades = Some(Fades {
        in_shape: Default::default(),
        out_shape: Default::default(),
        first: 0,
        end: 600,
        fade_in: 100,
        fade_out: 50,
    });
    let doc = Session {
        version: 1,
        locations: vec![],
        minimum_frames: Some(1_000),
        sample_rate: 48_000,
        tracks: vec![
            track("Kick", vec![kick]),
            track("Snare", vec![clip("S.wav", 100, 10, 600)]),
            side("Two · L", "K.wav", 1),
            side("Two · R", "S.wav", 2),
            Track::auxiliary("Bus".into()),
        ],
        grouping: Default::default(),
        timecode: Default::default(),
        pan_depth: Default::default(),
        bit_depth: Default::default(),
        song: None,
        split_stereo: false,
        bar_offset: 0,
        container: Default::default(),
        outputs: vec![],
        loose: vec![],
        video: None,
    };
    Ok(Bench {
        path: dir.path().join("song.brotools"),
        dir,
        pool: MediaPool::default(),
        doc,
    })
}
impl Bench {
    fn render(&mut self) -> Result<Vec<[f32; 2]>> {
        let mut player = self.doc.audition(&self.path, &mut self.pool)?;
        let mut out = vec![[0.; 2]; player.end() as usize];
        player.play();
        for part in out.chunks_mut(97) {
            player.render(part);
        }
        Ok(out)
    }
}
fn set<const N: usize>(all: [usize; N]) -> BTreeSet<usize> {
    all.into()
}
fn at(doc: &Session, name: &str) -> usize {
    let found = doc.tracks.iter().position(|t| t.name == name);
    found.unwrap_or_else(|| panic!("no track {name}"))
}
/// The tracks the user sees.
fn rows(doc: &Session) -> Vec<&str> {
    let all = doc.tracks.iter().filter(|t| !t.props.aside);
    all.map(|t| t.name.as_str()).collect()
}
fn lists(doc: &Session, track: usize) -> Vec<String> {
    doc.playlists(track).into_iter().map(|p| p.name).collect()
}
fn show(doc: &mut Session, track: &str, playlist: &str) -> Result<()> {
    let i = at(doc, track);
    let all = doc.playlists(i).into_iter();
    let lane = all.filter(|p| p.name == playlist).map(|p| p.lane).next();
    doc.choose_playlist(i, lane.ok_or("no such playlist")?)
}
fn group(doc: &mut Session, id: u8, tracks: BTreeSet<usize>) -> Result<()> {
    let group = Group {
        edit: true,
        edit_on: true,
        mix: true,
        mix_on: true,
        ..doc.group(0).unwrap()
    };
    let group = Group {
        id,
        name: "Drums".into(),
        ..group
    };
    doc.put_group(group, &tracks, None, true)
}

#[test]
fn a_new_playlist_is_empty_and_the_old_one_comes_back_whole() -> Result<()> {
    let mut b = bench()?;
    let i = 0;
    b.doc.tracks[i].gain = 0.5;
    b.doc.tracks[i].gain_points = vec![
        GainPoint {
            frame: 0,
            gain: 1.,
            step: false,
        },
        GainPoint {
            frame: 500,
            gain: 0.25,
            step: false,
        },
    ]
    .into();
    let before = b.doc.clone();
    let full = b.render()?;
    assert_eq!(b.doc.playlist_name(0)?, "Kick.01");
    b.doc.new_playlists(&set([0]), None, false)?;
    assert_eq!(rows(&b.doc)[..2], ["Kick.01", "Snare"]);
    assert_eq!(lists(&b.doc, 0), ["Kick", "Kick.01"]);
    let now = &b.doc.tracks[0];
    assert!(now.clips.is_empty());
    // The mixer strip and its automation stay with the track.
    assert_eq!(now.gain, 0.5);
    assert_eq!(now.gain_points, before.tracks[0].gain_points);
    let aside = b.doc.playlists(0)[0].lane;
    assert!(b.doc.is_aside(aside) && !b.doc.is_shown(aside) && !b.doc.is_active(aside));
    assert_eq!(b.doc.tracks[aside].clips, before.tracks[0].clips);
    assert!(b.doc.tracks[aside].gain_points.is_empty());
    // What is heard is a session without that clip.
    let without = b.render()?;
    let kept = b.doc.clone();
    b.doc = before.clone();
    b.doc.tracks[0].clips.clear();
    assert_eq!(without, b.render()?);
    b.doc = kept;
    show(&mut b.doc, "Kick.01", "Kick")?;
    assert_eq!(rows(&b.doc), rows(&before));
    assert_eq!(b.doc.tracks[0].clips, before.tracks[0].clips);
    assert_eq!(b.render()?, full);
    // To choose the one that shows changes nothing.
    let same = b.doc.clone();
    show(&mut b.doc, "Kick", "Kick")?;
    assert_eq!(b.doc, same);
    Ok(())
}

#[test]
fn copies_keep_what_shows_and_numbers_count_on() -> Result<()> {
    let mut b = bench()?;
    let own = b.doc.tracks[0].clips.clone();
    b.doc.new_playlists(&set([0]), None, true)?;
    assert_eq!(b.doc.tracks[0].clips, own);
    b.doc.tracks[0].clips[0].start = 77;
    b.doc.new_playlists(&set([0]), Some(" Best "), true)?;
    b.doc.new_playlists(&set([0]), None, false)?;
    assert_eq!(lists(&b.doc, 0), ["Kick", "Kick.01", "Best", "Best.03"]);
    show(&mut b.doc, "Best.03", "Kick")?;
    assert_eq!(b.doc.tracks[0].clips, own);
    show(&mut b.doc, "Kick", "Kick.01")?;
    assert_eq!(b.doc.tracks[0].clips[0].start, 77);
    // The list keeps its order whatever shows.
    assert_eq!(lists(&b.doc, 0), ["Kick", "Kick.01", "Best", "Best.03"]);
    for (later, name) in [
        (true, "Best"),
        (true, "Best.03"),
        (true, "Kick"),
        (false, "Best.03"),
    ] {
        b.doc.step_playlists(&set([0]), later)?;
        assert_eq!(rows(&b.doc)[0], name);
    }
    // A name that is in use is refused, and nothing has changed.
    let before = b.doc.clone();
    for name in ["Snare", "Two", "Kick", " "] {
        let refused = b.doc.new_playlists(&set([0]), Some(name), false);
        assert!(refused.is_err(), "{name}");
        b.doc = before.clone();
    }
    assert!(
        b.doc
            .new_playlists(&set([at(&before, "Bus")]), None, false)
            .is_err()
    );
    assert!(b.doc.new_playlists(&BTreeSet::new(), None, false).is_err());
    assert_eq!(b.doc, before);
    Ok(())
}

#[test]
fn a_name_with_a_number_counts_from_there() -> Result<()> {
    let mut b = bench()?;
    b.doc.tracks[0].name = "Kick.04".into();
    b.doc.tracks[1].name = "Kick.05".into();
    b.doc.new_playlists(&set([0]), None, false)?;
    assert_eq!(lists(&b.doc, 0), ["Kick.04", "Kick.06"]);
    let last = at(&b.doc, "Bus");
    b.doc.tracks[last].name = "Mix 1.5".into();
    b.doc.tracks[last].routing.auxiliary = false;
    assert_eq!(b.doc.playlist_name(last)?, "Mix 1.5.01");
    Ok(())
}

fn shared_warp_alternate(live: bool) -> Result<()> {
    use brotools_engine::{Elastic, WarpEdit};
    let mut b = bench()?;
    b.doc.bind_media(&b.path)?;
    b.doc.set_elastic(&set([2, 3]), Some(Elastic::Varispeed))?;
    if live {
        b.doc.stretch_live(&set([2, 3]), true)?;
    }
    let mut make = |doc: &mut Session, to| -> Result<()> {
        doc.warp_clips(
            &b.path,
            &mut b.pool,
            &[((2, 0), WarpEdit::Move(160, to))],
            &Reserved::default(),
            &Watch::default(),
        )?;
        Ok(())
    };
    let mut alternate = b.doc.clone();
    make(&mut alternate, 190)?;
    make(&mut b.doc, 130)?;
    b.doc.new_playlists(&set([2]), None, true)?;
    let other = [2, 3].map(|t| {
        b.doc
            .playlists(t)
            .into_iter()
            .find(|p| p.lane != t)
            .unwrap()
            .lane
    });
    for (s, t) in other.into_iter().zip([2, 3]) {
        b.doc.tracks[s].clips.clone_from(&alternate.tracks[t].clips);
        assert_eq!(
            b.doc.tracks[s].clips[0]
                .props
                .warp
                .as_ref()
                .unwrap()
                .cuts
                .len(),
            2
        );
    }
    let ungrouped = b.doc.clone();
    b.doc.group_clips(&set([2]), 0..400, Some("Warp pair"))?;
    let before = b.doc.clone();
    let heard = b.render()?;
    let choices = b.doc.matching_alternates((3, 0), Default::default())?;
    assert_eq!(choices.len(), 1);
    let pair = choices[0].linked_replacements(&b.path)?;
    let mut history = History::default();
    history.record(before.clone());
    for (t, c) in pair {
        assert_eq!(c.props.warp, alternate.tracks[t].clips[0].props.warp);
        b.doc.tracks[t].clips[0] = c;
    }
    let output = b.render()?;
    assert!(output != heard);
    let save = b.path.with_file_name("Pair.brotools");
    b.doc.save_new(&save)?;
    b.doc = Session::load(&save)?;
    assert!(b.render()? == output);
    assert!(history.undo(&mut b.doc) && b.doc == before);
    b.doc.tracks[other[1]].clips[0]
        .props
        .warp
        .as_mut()
        .unwrap()
        .cuts
        .reverse();
    assert!(
        b.doc
            .matching_alternates((2, 0), Default::default())?
            .is_empty()
    );
    for side in other {
        let w = b.doc.tracks[side].clips[0].props.warp.as_mut().unwrap();
        w.cuts.retain(|s| s.media == std::path::Path::new("K.wav"));
    }
    assert!(
        b.doc
            .matching_alternates((3, 0), Default::default())?
            .is_empty()
    );
    // A single unlinked group member can still carry the complete analysis.
    b.doc = ungrouped;
    for t in [2, 3, other[0], other[1]] {
        b.doc.tracks[t].take = None;
        b.doc.tracks[t].props.aside = false;
        b.doc.tracks[t].props.playlist = None;
        b.doc.tracks[t].props.elastic = Some(Elastic::Varispeed);
        b.doc.tracks[t].props.real_time = live;
    }
    b.doc.tracks[other[1]].clips.clear();
    b.doc.group_clips(&set([2, 3]), 0..1000, Some("Shared"))?;
    let grouped = b.doc.clone();
    let choices = b.doc.matching_alternates((2, 0), Default::default())?;
    assert_eq!(choices.len(), 1);
    b.doc.tracks[2].clips[0] = choices[0].replacement(&b.path)?;
    assert_eq!(
        b.doc.tracks[2].clips[0].props.warp,
        alternate.tracks[2].clips[0].props.warp
    );
    assert_eq!(b.doc.tracks[3], grouped.tracks[3]);
    assert_eq!(b.doc.whole_clips(&[(2, 0)].into())?.len(), 2);
    b.render()?;
    Ok(())
}

#[test]
fn both_sides_of_a_pair_switch_together() -> Result<()> {
    shared_warp_alternate(true)?;
    shared_warp_alternate(false)?;
    let mut b = bench()?;
    let before = b.doc.clone();
    let full = b.render()?;
    // Either side stands for both.
    b.doc.new_playlists(&set([3]), None, false)?;
    assert_eq!(rows(&b.doc)[2..4], ["Two.01 · L", "Two.01 · R"]);
    assert!(b.doc.tracks[2].clips.is_empty() && b.doc.tracks[3].clips.is_empty());
    assert_eq!(lists(&b.doc, 2), ["Two", "Two.01"]);
    assert_eq!(b.doc.linked([2]), set([2, 3]));
    let lane = b.doc.playlists(3)[0].lane;
    b.doc.choose_playlist(3, lane)?;
    assert_eq!(b.doc.tracks[2].clips, before.tracks[2].clips);
    assert_eq!(b.doc.tracks[3].clips, before.tracks[3].clips);
    assert_eq!(b.render()?, full);
    // Either side can choose a complete alternate pair from an inactive playlist.
    b.doc = before.clone();
    b.doc.new_playlists(&set([2]), None, true)?;
    let source = [2, 3].map(|t| {
        b.doc
            .playlists(t)
            .into_iter()
            .find(|p| p.lane != t)
            .unwrap()
            .lane
    });
    let [l, r] = source;
    for (t, s) in [2, 3].into_iter().zip(source) {
        b.doc.tracks[t].clips[0].props.rating = Some(4);
        let alternate = &mut b.doc.tracks[s].clips[0];
        alternate.offset = 100 + t as u64;
        alternate.props.rating = Some(4);
    }
    let rule = brotools_engine::MatchCriteria {
        family: true,
        rating: true,
        ..Default::default()
    };
    for (selected, other) in [(2, 3), (3, 2)] {
        let choices = b.doc.matching_alternates((selected, 0), rule)?;
        assert_eq!(choices.len(), 1);
        assert!(choices[0].replacement(&b.path).is_err());
        let [(first, a), (second, b)] = choices[0].linked_replacements(&b.path)?;
        assert_eq!((first, second), (selected, other));
        assert_eq!(
            (a.offset, b.offset),
            (100 + first as u64, 100 + second as u64)
        );
    }
    let mut grouped = b.doc.clone();
    grouped.group_clips(&set([0, 2]), 0..700, Some("Ensemble"))?;
    grouped.separate_range(&set([0, 2]), 0..500)?;
    let before_group = grouped.clone();
    let choices = grouped.matching_alternates((3, 0), rule)?;
    assert_eq!(choices.len(), 1);
    for (t, next) in choices[0].linked_replacements(&b.path)? {
        let original = &before_group.tracks[t].clips[0];
        let shift = next.offset as i64 - original.offset as i64;
        let mut expected = original.props.groups.clone();
        assert!(expected.iter().any(|g| g.cut_from.is_some()));
        for g in &mut expected {
            g.start += shift;
            if let Some(origin) = &mut g.cut_from {
                origin.start += shift;
            }
        }
        assert_eq!(next.props.groups, expected);
        grouped.tracks[t].clips[0] = next;
    }
    assert_eq!(grouped.tracks[0], before_group.tracks[0]);
    assert_eq!(grouped.whole_clips(&[(3, 0)].into())?.len(), 3);
    grouped.matching_alternates((2, 0), rule)?;
    grouped.tracks[0].clips[0].props.lock.edit = true;
    assert!(grouped.matching_alternates((3, 0), rule).is_err());
    grouped.tracks[0].clips[0].props.lock.edit = false;
    grouped.tracks[2].clips[0].props.groups[0]
        .cut_from
        .as_mut()
        .unwrap()
        .id += 1;
    assert!(grouped.matching_alternates((2, 0), rule).is_err());
    b.doc.tracks[l].clips[0].props.rating = Some(3);
    assert!(b.doc.matching_alternates((3, 0), rule)?.is_empty());
    b.doc.tracks[l].clips[0].props.rating = Some(4);
    b.doc.tracks[l].clips[0].frames -= 1;
    assert!(b.doc.matching_alternates((3, 0), rule)?.is_empty());
    b.doc.tracks[l].clips[0].frames += 1;
    b.doc.tracks[r].clips[0].media = "missing-recording.wav".into();
    let unchanged = b.doc.clone();
    let choices = b.doc.matching_alternates((2, 0), rule)?;
    assert_eq!(choices.len(), 1);
    assert!(choices[0].linked_replacements(&b.path).is_err());
    assert_eq!(b.doc, unchanged);
    b.doc.tracks[2].clips[0].props.lock.edit = true;
    assert!(b.doc.matching_alternates((3, 0), rule).is_err());
    // Pairs whose names do not say the side get one.
    b.doc = before.clone();
    (b.doc.tracks[2].name, b.doc.tracks[3].name) = ("Room a".into(), "Room b".into());
    b.doc.new_playlists(&set([2]), None, true)?;
    assert_eq!(rows(&b.doc)[2..4], ["Room a.01 · L", "Room a.01 · R"]);
    b.doc.step_playlists(&set([2]), false)?;
    assert_eq!(rows(&b.doc)[2..4], ["Room a", "Room b"]);
    Ok(())
}

#[test]
fn an_edit_group_keeps_its_playlists_in_step() -> Result<()> {
    let mut b = bench()?;
    let before = b.doc.clone();
    b.doc.new_playlists(&set([0]), None, false)?;
    let snare = at(&b.doc, "Snare");
    let kick = at(&b.doc, "Kick.01");
    group(&mut b.doc, 1, set([kick, snare]))?;
    // Playlists that are not showing are in no group.
    let member = |t: &&Track| t.props.groups.contains(&1);
    assert_eq!(b.doc.tracks.iter().filter(member).count(), 2);
    // The first free number for both.
    b.doc.new_playlists(&set([snare]), None, false)?;
    assert_eq!(rows(&b.doc)[..2], ["Kick.02", "Snare.02"]);
    // Snare has no 01 and gets an empty one.
    show(&mut b.doc, "Kick.02", "Kick.01")?;
    assert_eq!(rows(&b.doc)[..2], ["Kick.01", "Snare.01"]);
    let snare = at(&b.doc, "Snare.01");
    assert!(b.doc.tracks[snare].clips.is_empty());
    assert_eq!(lists(&b.doc, snare), ["Snare", "Snare.01", "Snare.02"]);
    show(&mut b.doc, "Snare.01", "Snare")?;
    assert_eq!(rows(&b.doc)[..2], ["Kick", "Snare"]);
    let snare = at(&b.doc, "Snare");
    assert_eq!(b.doc.tracks[0].clips, before.tracks[0].clips);
    assert_eq!(b.doc.tracks[snare].clips, before.tracks[1].clips);
    // Each track is stepped once, also if all of them are selected.
    b.doc.step_playlists(&set([0, snare]), true)?;
    assert_eq!(rows(&b.doc)[..2], ["Kick.01", "Snare.01"]);
    // A track that joins later is taken along to a take it never had.
    let pair = at(&b.doc, "Two · L");
    let snare = at(&b.doc, "Snare.01");
    group(&mut b.doc, 1, set([0, snare, pair]))?;
    show(&mut b.doc, "Kick.01", "Kick.02")?;
    assert_eq!(
        rows(&b.doc),
        ["Kick.02", "Snare.02", "Two.02 · L", "Two.02 · R", "Bus"]
    );
    b.doc.new_playlists(&set([0]), None, true)?;
    assert_eq!(rows(&b.doc)[2..4], ["Two.03 · L", "Two.03 · R"]);
    // A group that is off, or suspended, takes nobody along.
    b.doc.switch_group(1, Some(false), None)?;
    show(&mut b.doc, "Kick.03", "Kick")?;
    let snare = at(&b.doc, "Snare.03");
    assert!(b.doc.is_shown(snare));
    b.doc.switch_group(1, Some(true), None)?;
    b.doc.grouping.suspended = true;
    show(&mut b.doc, "Kick", "Kick.02")?;
    assert_eq!(rows(&b.doc)[..2], ["Kick.02", "Snare.03"]);
    Ok(())
}

#[test]
fn the_all_group_leaves_playlists_aside_alone() -> Result<()> {
    let mut b = bench()?;
    b.doc.new_playlists(&set([0]), None, false)?;
    b.doc.switch_group(0, None, Some(true))?;
    let aside = b.doc.playlists(0)[0].lane;
    assert!(!b.doc.followers(0, Attribute::Volume).contains(&aside));
    b.doc.set_mutes(true);
    assert!(b.doc.tracks[0].mute && !b.doc.tracks[aside].mute);
    assert!(!b.doc.chosen()[aside] && b.doc.chosen()[0]);
    b.doc.set_mutes(false);
    assert!(!b.doc.tracks[0].mute && b.doc.chosen()[0]);
    Ok(())
}

#[test]
fn sessions_keep_playlists_and_old_ones_stay_as_they_are() -> Result<()> {
    let mut b = bench()?;
    let plain = serde_json::to_string(&b.doc)?;
    assert!(!plain.contains("aside") && !plain.contains("playlist"));
    assert_eq!(serde_json::from_str::<Session>(&plain)?, b.doc);
    b.doc.new_playlists(&set([0, 2]), None, false)?;
    b.doc.bind_media(&b.path)?;
    b.doc.save_new(&b.path)?;
    let mut again = Session::load(&b.path)?;
    assert_eq!(again, b.doc);
    show(&mut again, "Kick.01", "Kick")?;
    assert_eq!(again.tracks[0].clips.len(), 1);
    // Collected with their recordings, although only they use them.
    b.doc.tracks.retain(|t| t.name != "Snare");
    let to = b.dir.path().join("Whole");
    let made = b.doc.collect_media(&b.path, &to, None)?;
    let whole = Session::load(&made)?;
    let lane = whole.playlists(0)[0].lane;
    let file = to.join(&whole.tracks[lane].clips[0].media);
    assert_eq!(
        std::fs::read(file)?,
        std::fs::read(b.dir.path().join("K.wav"))?
    );
    // Undo and a lane that is aside keep the names of files taken.
    let kick = b.dir.path().join("K.wav");
    let history = History::default();
    assert!(history.verify_take_path(&b.path, &b.doc, &kick).is_err());
    Ok(())
}

#[test]
fn a_file_that_only_a_playlist_aside_needs_may_be_missing() -> Result<()> {
    let mut b = bench()?;
    b.doc.new_playlists(&set([0]), None, false)?;
    let lane = b.doc.playlists(0)[0].lane;
    b.doc.tracks[lane].clips[0].media = "Gone.wav".into();
    b.doc.tracks[lane].clips[0].start = 50_000;
    // It still counts for the length, so that a switch does not move the cursor.
    assert_eq!(b.render()?.len(), 50_600);
    b.doc.save_new(&b.path)?;
    show(&mut b.doc, "Kick.01", "Kick")?;
    assert!(b.doc.audition(&b.path, &mut b.pool).is_err());
    Ok(())
}

#[test]
fn deleting_a_playlist_leaves_what_others_use() -> Result<()> {
    let mut b = bench()?;
    // Only the playlist that goes knows what the file held.
    b.doc.tracks[2].clips[0].sha256 = None;
    b.doc.new_playlists(&set([0]), None, false)?;
    let lane = b.doc.playlists(0)[0].lane;
    let known = brotools_engine::file_sha256(&b.dir.path().join("K.wav"))?;
    b.doc.tracks[lane].clips[0].sha256 = Some(known.clone());
    assert!(b.doc.delete_playlists(0, &set([0])).is_err());
    let before = b.doc.clone();
    b.doc.delete_playlists(0, &set([lane]))?;
    assert_eq!(rows(&b.doc), rows(&before));
    let two = at(&b.doc, "Two · L");
    assert_eq!(b.doc.tracks[two].clips[0].sha256, Some(known));
    assert!(b.dir.path().join("K.wav").is_file());
    // A track with one playlist is like any other again, and counts on.
    assert_eq!(b.doc.tracks[0].take, None);
    assert_eq!(lists(&b.doc, 0), ["Kick.01"]);
    b.doc.new_playlists(&set([0]), None, false)?;
    assert_eq!(lists(&b.doc, 0), ["Kick.01", "Kick.02"]);
    // Both sides of a pair go.
    b.doc.new_playlists(&set([two + 1]), None, false)?;
    let count = b.doc.tracks.len();
    let two = at(&b.doc, "Two.01 · L");
    let lanes = set([b.doc.playlists(two)[0].lane]);
    assert!(b.doc.delete_playlists(0, &lanes).is_err());
    b.doc.delete_playlists(two, &lanes)?;
    assert_eq!(b.doc.tracks.len(), count - 2);
    assert_eq!(b.doc.linked([two]).len(), 2);
    b.render()?;
    Ok(())
}

fn matching_alternates() -> Result<()> {
    use brotools_engine::{MatchCriteria, MatchTime};
    let mut b = bench()?;
    let doc = &mut b.doc;
    let mut ids = doc.clone();
    let mut takes = [clip("K.wav", 0, 10, 100), clip("K.wav", 0, 110, 100)];
    ids.identify_take(0, &mut takes);
    let mut other = clip("K.wav", 0, 210, 100);
    ids.identify_take(1, std::slice::from_mut(&mut other));
    let rule = MatchCriteria {
        recorded: true,
        ..Default::default()
    };
    ids.tracks[1].clips = vec![clip("S.wav", 0, 0, 600)];
    assert!(
        !ids.matching_alternates((0, 0), MatchCriteria::default())?
            .is_empty()
    );
    assert!(ids.matching_alternates((0, 0), rule)?.is_empty());
    let mut pair = [clip("K.wav", 0, 20, 100), clip("S.wav", 0, 20, 100)];
    for (t, c) in [2, 3].into_iter().zip(&mut pair) {
        ids.identify_take(t, std::slice::from_mut(c));
    }
    assert!(pair[0].props.recorded_on.is_some());
    assert_eq!(pair[0].props.recorded_on, pair[1].props.recorded_on);
    ids.tracks[0].clips = vec![takes[0].clone(), other];
    ids.tracks[1].clips = vec![takes[1].clone()];
    ids.tracks[0].name = "Renamed".into();
    let matches = ids.matching_alternates((0, 0), rule)?;
    assert_eq!(matches.len(), 1);
    assert_eq!(matches[0].clip, &takes[1]);
    let made = ids.duplicate_tracks(&set([0]), &Duplicate::default())?;
    let copy = *made.first().unwrap();
    assert_eq!(ids.tracks[copy].props.recording_id, None);
    assert_eq!(
        ids.tracks[copy].clips[0].props.recorded_on,
        takes[0].props.recorded_on
    );
    let mut fresh = takes[0].clone();
    ids.identify_take(copy, std::slice::from_mut(&mut fresh));
    assert_ne!(fresh.props.recorded_on, takes[0].props.recorded_on);
    let mut group = doc.clone();
    group.tracks.truncate(2);
    group.tracks[0].clips.push(clip("K.wav", 600, 600, 400));
    group.tracks[1].clips = vec![clip("S.wav", 0, 20, 600), clip("S.wav", 650, 750, 100)];
    group.group_clips(&set([0]), 0..1000, Some("Kit"))?;
    group.separate_range(&set([0]), 0..800)?;
    let key = Clips::from([(0, 0)]);
    let pair = group.whole_clips(&key)?;
    assert_eq!(pair.len(), 2);
    let mut anchor = group.tracks[0].clips[0].props.groups[0].clone();
    anchor.start += 20;
    anchor.cut_from.as_mut().unwrap().start += 20;
    let rule = MatchCriteria {
        time: MatchTime::Any,
        ..Default::default()
    };
    let choices = group.matching_alternates((0, 0), rule)?;
    assert_eq!(choices.len(), 1);
    let choice = choices[0].replacement(&b.path)?;
    assert_eq!(choice.props.groups, [anchor]);
    let old = group.clone();
    group.tracks[0].clips[0] = choice;
    assert_eq!(group.whole_clips(&key)?, pair);
    assert_eq!(&group.tracks[0].clips[1..], &old.tracks[0].clips[1..]);
    assert_eq!(group.tracks[1], old.tracks[1]);
    let path = b.dir.path().join("Grouped.brotools");
    group.save_new(&path)?;
    assert_eq!(Session::load(&path)?, group);
    group.ungroup_clips(&key, true)?;
    group.regroup_clips(&pair)?;
    assert_eq!(group.whole_clips(&key)?, pair);
    group.tracks[0].clips[1].props.lock.edit = true;
    assert!(group.matching_alternates((0, 0), rule).is_err());
    doc.tracks[0].name = "Gtr.L".into();
    let guide = &mut doc.tracks[0].clips[0];
    guide.props.name = Some("Gtr.L_01".into());
    guide.props.rating = Some(4);
    guide.muted = true;
    guide.props.layer = 2;
    doc.duplicate_take(0)?;
    let take = at(doc, "Gtr.L · Take 1");
    let mut alt = clip("S.wav", 0, 20, 600);
    alt.props.name = Some("Gtr.L_02-01".into());
    alt.props.rating = Some(4);
    doc.tracks[take].clips = vec![alt.clone()];
    let mut listed = alt.clone();
    listed.props.name = Some("Gtr.L_03".into());
    listed.props.user_stamp = Some(doc.timecode.origin(doc.sample_rate));
    listed.props.rating = Some(3);
    listed.frames = 400;
    doc.loose.push(listed);
    let mut unknown = alt.clone();
    unknown.props.name = Some("Guitar.L_01".into());
    doc.loose.push(unknown);
    let mut rule = MatchCriteria {
        family: true,
        recorded: false,
        name: true,
        rating: true,
        time: MatchTime::StartEnd,
    };
    let choices = doc.matching_alternates((0, 0), rule)?;
    assert_eq!(choices.len(), 1);
    let chosen = choices[0].replacement(&b.path)?;
    assert_eq!((chosen.start, chosen.offset, chosen.frames), (0, 20, 600));
    assert_eq!(chosen.props.layer, 2);
    assert!(chosen.muted);
    assert_eq!(doc.tracks[take].clips[0], alt);
    rule.family = false;
    rule.rating = false;
    let count = |r| -> Result<usize> { Ok(doc.matching_alternates((0, 0), r)?.len()) };
    assert_eq!(count(rule)?, 1);
    rule.time = MatchTime::Within;
    assert_eq!(count(rule)?, 2);
    rule.time = MatchTime::Start;
    assert_eq!(count(rule)?, 1);
    rule.time = MatchTime::Any;
    assert_eq!(count(rule)?, 2);
    rule.name = false;
    assert_eq!(count(rule)?, 4);
    rule.time = MatchTime::Overlap;
    assert_eq!(count(rule)?, 3);
    rule.rating = true;
    assert_eq!(count(rule)?, 1);
    doc.tracks[0].clips.push(clip("K.wav", 600, 600, 50));
    doc.tracks[take].clips[0].frames = 601;
    assert!(
        doc.matching_alternates((0, 0), rule)?[0]
            .replacement(&b.path)
            .is_err()
    );
    let mut neighbor = clip("K.wav", 550, 600, 100);
    neighbor.fades = Some(Fades {
        first: 600,
        end: 700,
        fade_in: 50,
        fade_out: 0,
        in_shape: Default::default(),
        out_shape: Default::default(),
    });
    doc.tracks[0].clips[1] = neighbor.clone();
    assert!(
        doc.matching_alternates((0, 0), rule)?[0]
            .replacement(&b.path)
            .is_err()
    );
    doc.tracks[take].clips[0].frames = 600;
    let swapped = doc.matching_alternates((0, 0), rule)?[0].replacement(&b.path)?;
    assert!(swapped.crossfades(&neighbor));
    let mut trimmed = doc.clone();
    let lane = &mut trimmed.tracks[0];
    lane.clips[0].offset = 10;
    lane.clips[0].frames = 580;
    lane.clips[1].start = 540;
    assert!(lane.clips[0].crossfades(&lane.clips[1]));
    trimmed.tracks[take].clips[0].frames = 580;
    let exchange = |d: &Session| d.matching_alternates((0, 0), rule)?[0].replacement(&b.path);
    let part = exchange(&trimmed)?;
    assert!(part.crossfades(&trimmed.tracks[0].clips[1]));
    for i in 0..580 {
        assert_eq!(
            part.fades.unwrap().level(i + 20),
            trimmed.tracks[0].clips[0].fades.unwrap().level(i + 10)
        );
    }
    for offset in [5, 1420] {
        trimmed.tracks[take].clips[0].offset = offset;
        assert!(exchange(&trimmed).is_err());
    }
    for i in 0..600 {
        assert_eq!(
            swapped.fades.unwrap().level(i + 20),
            doc.tracks[0].clips[0].fades.unwrap().level(i)
        );
    }
    assert_eq!(doc.tracks[take].clips[0], alt);
    doc.tracks[0].clips[0].props.lock.edit = true;
    assert!(doc.matching_alternates((0, 0), rule).is_err());
    let mut before = doc.tracks[0].clips[0].clone();
    before.muted = false;
    before.props.lock.edit = false;
    doc.tracks = vec![track("Reference", vec![before, neighbor])];
    doc.loose.clear();
    let expected = b.render()?;
    let original = hound::WavReader::open(b.dir.path().join("K.wav"))?;
    let mut writer = hound::WavWriter::create(b.dir.path().join("Shift.wav"), original.spec())?;
    for _ in 0..20 {
        writer.write_sample(0f32)?;
    }
    for sample in original.into_samples::<f32>() {
        writer.write_sample(sample?)?;
    }
    writer.finalize()?;
    let mut next = swapped;
    next.muted = false;
    next.media = "Shift.wav".into();
    b.doc.tracks[0].clips[0] = next;
    assert!(expected[550..600].iter().any(|x| x[0] != 0.));
    assert_eq!(b.render()?, expected);
    Ok(())
}

#[test]
fn takes_that_show_are_playlists_as_well() -> Result<()> {
    matching_alternates()?;
    let mut b = bench()?;
    b.doc.duplicate_take(0)?;
    let take = at(&b.doc, "Kick · Take 1");
    b.doc.tracks[take].clips[0].start = 300;
    b.doc.new_playlists(&set([0]), None, false)?;
    assert_eq!(lists(&b.doc, 0), ["Kick", "Kick · Take 1", "Kick.02"]);
    let take = at(&b.doc, "Kick · Take 1");
    assert!(b.doc.new_playlists(&set([take]), None, false).is_err());
    show(&mut b.doc, "Kick.02", "Kick · Take 1")?;
    assert_eq!(b.doc.tracks[0].clips[0].start, 300);
    // Its row now has what the track showed before, and is no less a take.
    assert!(rows(&b.doc).contains(&"Kick.02"));
    assert!(b.doc.tracks[at(&b.doc, "Kick.02")].mute);
    // Playing one take only, or muting the main one, wakes no playlist.
    let take = at(&b.doc, "Kick.02");
    b.doc.select_take(take)?;
    let on = b.doc.chosen();
    let aside = at(&b.doc, "Kick");
    assert!(on[take] && !on[0] && !on[aside] && !b.doc.tracks[aside].mute);
    b.doc.select_take(0)?;
    b.doc.comp_take(aside, 100..200)?;
    let own = &b.doc.tracks[0].clips;
    assert!(own.iter().any(|c| (c.start, c.frames) == (100, 100)));
    b.render()?;
    Ok(())
}

#[test]
fn keys_and_copies_follow_the_track() -> Result<()> {
    let mut b = bench()?;
    let mut gate = Insert::new("gate");
    gate.key = Some("Kick".into());
    b.doc.tracks[1].inserts.push(gate);
    let key = |doc: &Session| {
        let mut all = doc.tracks.iter().flat_map(|t| &t.inserts);
        all.next().and_then(|i| i.key.clone())
    };
    b.doc.new_playlists(&set([0]), None, true)?;
    assert_eq!(key(&b.doc).as_deref(), Some("Kick.01"));
    show(&mut b.doc, "Kick.01", "Kick")?;
    assert_eq!(key(&b.doc).as_deref(), Some("Kick"));
    // Duplicate Tracks takes them along or leaves them out.
    let mut what = Duplicate::default();
    let new = b.doc.duplicate_tracks(&set([0]), &what)?;
    let first = *new.first().unwrap();
    assert_eq!(b.doc.playlists(first).len(), 2);
    assert_ne!(b.doc.tracks[first].take, b.doc.tracks[0].take);
    what.alternates = false;
    let new = b.doc.duplicate_tracks(&set([0]), &what)?;
    let first = *new.first().unwrap();
    assert_eq!((new.len(), b.doc.playlists(first).len()), (1, 1));
    assert_eq!(b.doc.tracks[first].take, None);
    assert_eq!(b.doc.tracks[first].props.playlist, None);
    // They move, and go, with their track.
    let end = b.doc.tracks.len();
    let kick = at(&b.doc, "Kick");
    b.doc.move_tracks(&set([kick]), end, None)?;
    let kick = at(&b.doc, "Kick");
    assert_eq!(b.doc.playlists(kick).len(), 2);
    let aside = |d: &Session| (0..d.tracks.len()).filter(|&i| d.is_aside(i)).count();
    let snare = at(&b.doc, "Snare");
    b.doc.tracks[snare].inserts.clear();
    let held = aside(&b.doc);
    b.doc.delete_tracks(&set([kick]), false)?;
    assert_eq!(aside(&b.doc), held - 1);
    Ok(())
}

#[test]
fn clip_groups_part_where_a_playlist_goes_aside() -> Result<()> {
    let mut b = bench()?;
    b.doc.group_clips(&set([0, 1]), 0..800, None)?;
    b.doc.new_playlists(&set([0]), None, false)?;
    let snare = at(&b.doc, "Snare");
    let whole = b.doc.whole_clips(&Clips::from([(snare, 0)]))?;
    assert_eq!(whole, Clips::from([(snare, 0)]));
    // Within an edit group they go and come back together.
    let mut b = bench()?;
    group(&mut b.doc, 1, set([0, 1]))?;
    b.doc.group_clips(&set([0, 1]), 0..800, None)?;
    let clips = b.doc.tracks[0].clips.clone();
    b.doc.new_playlists(&set([0]), None, false)?;
    show(&mut b.doc, "Kick.01", "Kick")?;
    assert_eq!(b.doc.tracks[0].clips, clips);
    assert_eq!(b.doc.whole_clips(&Clips::from([(0, 0)]))?.len(), 2);
    // A copy is a group of its own.
    b.doc.new_playlists(&set([0]), None, true)?;
    assert_eq!(b.doc.whole_clips(&Clips::from([(0, 0)]))?.len(), 2);
    Ok(())
}

#[test]
fn what_is_left_without_them_is_named() -> Result<()> {
    let mut b = bench()?;
    let before = b.doc.clone();
    assert!(b.doc.without_playlists()?.1.is_empty());
    b.doc.new_playlists(&set([0]), None, true)?;
    b.doc
        .new_playlists(&set([at(&b.doc, "Two · R")]), None, true)?;
    let (plain, names) = b.doc.without_playlists()?;
    let named = names
        .iter()
        .map(|(_, n)| [&*n[0], &*n[1]])
        .collect::<Vec<_>>();
    assert_eq!(named, [["Kick.01", "Kick"], ["Two.01", "Two"]]);
    assert_eq!(plain.tracks.len(), before.tracks.len());
    for (now, was) in plain.tracks.iter().zip(&before.tracks) {
        assert_eq!((&now.clips, now.take), (&was.clips, was.take));
    }
    // A damaged file is refused.
    b.doc.tracks[0].props.aside = true;
    assert!(b.render().is_err());
    Ok(())
}

#[test]
fn a_frozen_track_keeps_its_playlist() -> Result<()> {
    let mut b = bench()?;
    b.doc.new_playlists(&set([0]), None, false)?;
    show(&mut b.doc, "Kick.01", "Kick")?;
    let mut gate = Insert::new("gate");
    gate.key = None;
    b.doc.tracks[0].inserts.push(gate);
    b.doc.save_new(&b.path)?;
    let reserved = Reserved::default();
    b.doc.freeze_tracks(
        &b.path,
        &mut b.pool,
        &[(0, None)],
        &reserved,
        &Watch::default(),
    )?;
    let before = b.doc.clone();
    // Its file would go on playing what is not there any more.
    assert!(show(&mut b.doc, "Kick", "Kick.01").is_err());
    assert!(b.doc.new_playlists(&set([0]), None, false).is_err());
    // A group it is in stays together, and does not switch in part.
    let snare = at(&b.doc, "Snare");
    group(&mut b.doc, 1, set([0, snare]))?;
    let grouped = b.doc.clone();
    assert!(b.doc.new_playlists(&set([snare]), None, false).is_err());
    assert_eq!(b.doc, grouped);
    assert_eq!(b.doc.tracks[0].clips, before.tracks[0].clips);
    Ok(())
}

#[test]
fn any_order_of_commands_loses_no_clip() -> Result<()> {
    let mut b = bench()?;
    let count = |doc: &Session| doc.tracks.iter().map(|t| t.clips.len()).sum::<usize>();
    group(&mut b.doc, 1, set([0, 1]))?;
    let mut seed = 5_u64;
    let mut roll = |below: usize| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(9);
        (seed >> 33) as usize % below
    };
    let mut history = History::default();
    for _ in 0..150 {
        let before = b.doc.clone();
        let shown = (0..before.tracks.len()).filter(|&i| !before.playlists(i).is_empty());
        let shown = shown.collect::<Vec<_>>();
        let i = shown[roll(shown.len())];
        match roll(6) {
            0 if before.tracks.len() < 60 => b.doc.new_playlists(&set([i]), None, false)?,
            1 => {
                let all = before.playlists(i);
                b.doc.choose_playlist(i, all[roll(all.len())].lane)?;
            }
            2 => b.doc.switch_group(1, Some(roll(2) == 0), None)?,
            3 => {
                _ = b
                    .doc
                    .move_tracks(&set([i]), roll(before.tracks.len()), None)?
            }
            n => b.doc.step_playlists(&set([i]), n == 4)?,
        }
        assert_eq!(count(&b.doc), 4);
        let mut names = b.doc.tracks.iter().map(|t| &t.name).collect::<Vec<_>>();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), b.doc.tracks.len());
        assert_eq!(rows(&b.doc).len(), 5);
        if b.doc != before {
            let after = b.doc.clone();
            history.record(before.clone());
            assert!(history.undo(&mut b.doc) && b.doc == before);
            assert!(history.redo(&mut b.doc) && b.doc == after);
        }
    }
    b.render()?;
    let steps = history.steps(&b.doc);
    assert!(steps.iter().any(|s| s.name == "New Playlist"));
    assert!(steps.iter().any(|s| s.name == "Change Playlist"));
    assert!(steps.iter().all(|s| s.name != "New Track"));
    Ok(())
}

#[test]
fn audiosuite_and_ranges_pass_playlists_aside_by() -> Result<()> {
    let mut b = bench()?;
    b.doc.new_playlists(&set([0]), None, false)?;
    let aside = b.doc.playlists(0)[0].lane;
    let snare = at(&b.doc, "Snare");
    // It lies between the rows that a selection goes across.
    assert!((0..snare).contains(&aside));
    b.doc.save_new(&b.path)?;
    let before = b.doc.tracks[aside].clone();
    assert_eq!(b.doc.linked(0..=snare), set([0, snare]));
    let mut target = Target {
        tracks: b.doc.linked(0..=snare),
        range: 150..400,
        clip: None,
    };
    let job = AudioSuite::new("trim");
    let progress = Progress::default();
    let (made, _) = job.render(&b.doc, &b.path, &mut b.pool, &target, &progress)?;
    assert_eq!(made.tracks[aside], before);
    assert_ne!(made.tracks[snare], b.doc.tracks[snare]);
    // Whoever asks for it by mistake is refused, also for a preview.
    target.tracks.insert(aside);
    let render = job.render(&b.doc, &b.path, &mut b.pool, &target, &progress);
    assert!(render.is_err());
    let folder = b.dir.path();
    let listen = job.preview(&b.doc, &b.path, &mut b.pool, &target, folder, &progress);
    assert!(listen.is_err());
    // So are commits and new names. Edits of a range leave it alone.
    let commit = Commit {
        tracks: set([aside]),
        up_to: None,
        range: None,
        consolidate: false,
        volume: false,
        pan: false,
        sends: true,
        groups: true,
        after_last: false,
        source: CommitSource::Keep,
    };
    let (none, watch) = (Reserved::default(), Watch::default());
    let refused = b
        .doc
        .commit_tracks(&b.path, &mut b.pool, &commit, &none, &watch);
    assert!(refused.unwrap_err().to_string().contains("not showing"));
    let names = [(aside, "Other".to_owned())].into();
    assert!(b.doc.rename_tracks(&names).is_err());
    let all = (0..b.doc.tracks.len()).collect();
    b.doc.clear_range(&all, 0..300, false)?;
    assert_eq!(b.doc.tracks[aside], before);
    Ok(())
}

#[test]
fn a_group_returns_to_its_originals_through_a_take() -> Result<()> {
    let mut b = bench()?;
    let before = b.doc.clone();
    b.doc.duplicate_take(0)?;
    let snare = at(&b.doc, "Snare");
    group(&mut b.doc, 1, set([0, snare]))?;
    show(&mut b.doc, "Kick", "Kick · Take 1")?;
    assert_eq!(b.doc.tracks[at(&b.doc, "Snare.01")].clips, []);
    // It also holds after the session was saved and opened.
    b.doc.save_new(&b.path)?;
    b.doc = Session::load(&b.path)?;
    show(&mut b.doc, "Kick · Take 1", "Kick")?;
    let snare = at(&b.doc, "Snare");
    assert_eq!(b.doc.tracks[snare].clips, before.tracks[1].clips);
    assert_eq!(lists(&b.doc, snare), ["Snare", "Snare.01"]);
    assert_eq!(lists(&b.doc, 0), ["Kick", "Kick · Take 1"]);
    // A take that comes later is numbered behind all others.
    b.doc.duplicate_take(0)?;
    b.doc.new_playlists(&set([0]), None, false)?;
    let last = lists(&b.doc, 0);
    assert_eq!(last[2..], ["Kick · Take 2", "Kick.03"]);
    Ok(())
}

#[test]
fn damaged_playlists_are_refused_everywhere() -> Result<()> {
    let mut b = bench()?;
    b.doc.new_playlists(&set([0, 2]), None, true)?;
    let whole = b.doc.clone();
    let left = b.doc.playlists(at(&whole, "Two.01 · L"))[0].lane;
    let (kick, right) = (b.doc.playlists(0)[0].lane, left + 1);
    assert_eq!(whole.tracks[right].name, "Two · R");
    type Damage<'a> = (&'a str, usize, fn(&mut Track));
    let damages: [Damage; 16] = [
        ("one side shows", right, |t| t.props.aside = false),
        ("two numbers", right, |t| t.props.playlist = Some(9)),
        ("no number", kick, |t| t.props.playlist = None),
        ("a double number", kick, |t| t.props.playlist = Some(1)),
        ("no take", kick, |t| t.take = None),
        ("main aside", 0, |t| t.props.aside = true),
        ("main without number", 0, |t| t.props.playlist = None),
        ("another shape", kick, |t| t.take.as_mut().unwrap().side = 1),
        ("another kind", 0, |t| t.routing.auxiliary = true),
        ("a side twice", right, |t| t.take.as_mut().unwrap().side = 1),
        ("plug-ins", kick, |t| t.inserts.push(Insert::new("gate"))),
        ("a group", kick, |t| _ = t.props.groups.insert(1)),
        ("a fader", kick, |t| t.gain = 0.5),
        ("comments", kick, |t| t.props.comments = "loud".into()),
        ("an input", kick, |t| {
            t.input = Some(Input {
                first: 0,
                stereo: false,
            })
        }),
        ("a folder", kick, |t| t.props.within = Some(1)),
    ];
    for (n, (what, i, damage)) in damages.into_iter().enumerate() {
        b.doc = whole.clone();
        damage(&mut b.doc.tracks[i]);
        if what == "another kind" {
            let told = b.doc.without_playlists().unwrap_err().to_string();
            assert!(told.contains("are not whole audio tracks"), "{told}");
        }
        assert!(b.render().is_err(), "played with {what}");
        let path = b.dir.path().join(format!("{n}.brotools"));
        assert!(b.doc.save_new(&path).is_err(), "saved with {what}");
        assert!(b.doc.without_playlists().is_err(), "exported with {what}");
        let damaged = b.doc.clone();
        let two = at(&b.doc, "Two.01 · L");
        assert!(b.doc.delete_playlists(two, &set([left])).is_err());
        assert!(b.doc.new_playlists(&set([0]), None, false).is_err());
        assert!(b.doc.step_playlists(&set([0]), true).is_err(), "{what}");
        assert!(b.doc.select_take(0).is_err(), "{what}");
        assert_eq!(b.doc, damaged);
    }
    b.doc = whole;
    b.render()?;
    Ok(())
}

#[test]
fn no_two_playlists_get_one_name() -> Result<()> {
    let mut b = bench()?;
    group(&mut b.doc, 1, set([0, 1]))?;
    let before = b.doc.clone();
    // Its own name stays with the old playlist. The others get theirs with it, and
    // Two is what the pair is called.
    for name in ["Kick", "Snare", "Snare.01", "Two", "Two · L", "Bus"] {
        let refused = b.doc.new_playlists(&set([0]), Some(name), false);
        assert!(refused.is_err(), "{name}");
        assert_eq!(b.doc, before);
    }
    // Only a side of a pair is a side. A mono track may be called like one.
    let mut b = bench()?;
    b.doc.tracks[0].name = "Room · L".into();
    assert_eq!((b.doc.title(0), b.doc.title(3)), ("Room · L", "Two"));
    b.doc.new_playlists(&set([0]), Some("Room"), false)?;
    b.doc.new_playlists(&set([0]), None, false)?;
    assert_eq!(lists(&b.doc, 0), ["Room · L", "Room", "Room.02"]);
    let named = b.doc.without_playlists()?.1;
    assert_eq!(named[0].1, ["Room.02", "Room · L"]);
    // An old session can have one name twice. The list still tells them apart.
    let lanes = b.doc.playlists(0);
    b.doc.tracks[lanes[1].lane].name = "Room · L".into();
    assert_eq!(lists(&b.doc, 0)[..2], ["Room · L (1)", "Room · L (2)"]);
    Ok(())
}

#[test]
fn other_clip_groups_outlive_the_one_that_parts() -> Result<()> {
    let mut b = bench()?;
    let starts = [0, 500, 700, 900, 1_100];
    b.doc.tracks[0].clips = starts.map(|start| clip("K.wav", start, 0, 100)).into();
    b.doc.tracks[1].clips = vec![clip("S.wav", 0, 0, 100)];
    b.doc.group_clips(&set([0]), 900..1_200, None)?;
    b.doc.group_clips(&set([0]), 500..800, None)?;
    let place = |doc: &Session, start| {
        let mut clips = doc.tracks[0].clips.iter();
        (0, clips.position(|c| c.start == start).unwrap())
    };
    let one = |doc: &Session, start| Clips::from([place(doc, start)]);
    let own = one(&b.doc, 500);
    b.doc.ungroup_clips(&own, false)?;
    b.doc.group_clips(&set([0, 1]), 0..100, None)?;
    let kept = b.doc.tracks[0].clips.clone();
    for copy in [false, true] {
        let mut doc = b.doc.clone();
        doc.new_playlists(&set([0]), None, copy)?;
        if copy {
            // What shows can be put back together as well, and alone.
            assert_eq!(doc.tracks[0].clips, kept);
            let own = one(&doc, 500);
            doc.regroup_clips(&own)?;
        }
        show(&mut doc, "Kick.01", "Kick")?;
        let own = one(&doc, 500);
        doc.regroup_clips(&own)?;
        let pair = doc.whole_clips(&one(&doc, 500))?;
        assert_eq!(pair, [place(&doc, 500), place(&doc, 700)].into());
        assert_eq!(doc.whole_clips(&one(&doc, 900))?.len(), 2);
        // Only the group that went across has parted.
        assert_eq!(doc.whole_clips(&one(&doc, 0))?.len(), 1);
    }
    Ok(())
}

#[test]
fn the_last_playlist_leaves_a_plain_track() -> Result<()> {
    let mut b = bench()?;
    let gone = |doc: &Session, i| {
        let lanes = doc.playlists(i).into_iter().filter(|l| l.aside);
        lanes.map(|l| l.lane).collect::<BTreeSet<_>>()
    };
    for (track, name) in [("Kick", "Best"), ("Two · L", "Wide")] {
        let i = at(&b.doc, track);
        b.doc.new_playlists(&set([i]), Some(name), true)?;
        let lanes = gone(&b.doc, i);
        b.doc.delete_playlists(i, &lanes)?;
        for i in b.doc.linked([i]) {
            assert_eq!(b.doc.tracks[i].props.playlist, None);
        }
        // Nothing is left that a file could lose without a word.
        assert_eq!(b.doc.playlist_name(i)?, format!("{name}.01"));
    }
    assert_eq!(b.doc.tracks[0].take, None);
    // Where takes still show, their numbers go on.
    b.doc.duplicate_take(0)?;
    b.doc.new_playlists(&set([0]), None, false)?;
    let lanes = gone(&b.doc, 0);
    b.doc.delete_playlists(0, &lanes)?;
    assert_eq!(lists(&b.doc, 0), ["Best · Take 1", "Best.02"]);
    b.render()?;
    Ok(())
}

#[test]
fn time_put_into_the_session_reaches_all_playlists() -> Result<()> {
    let mut b = bench()?;
    b.doc.new_playlists(&set([0]), None, true)?;
    let place = |bar| Place {
        bar,
        beat: 1,
        tick: 0,
    };
    let bars = Realign::Bars { samples: true };
    b.doc.insert_time(place(1), place(2), None, bars)?;
    let lanes = b.doc.playlists(0);
    let starts = |doc: &Session| [0, 1].map(|n: usize| doc.tracks[lanes[n].lane].clips[0].start);
    let [old, new] = starts(&b.doc);
    assert!(old > 0 && old == new && b.doc.is_aside(lanes[0].lane));
    b.doc.cut_time(place(1), place(2), bars)?;
    assert_eq!(starts(&b.doc), [0, 0]);
    Ok(())
}

#[test]
fn commands_on_all_tracks_leave_playlists_plain() -> Result<()> {
    let mut b = bench()?;
    b.doc.new_playlists(&set([0]), None, true)?;
    // A folder that a master mutes hands that down when it goes.
    b.doc.move_to_new_folder(&set([0]), "All", false, false)?;
    b.doc.add_vca("Lead", 0)?;
    let (folder, master) = (at(&b.doc, "All"), at(&b.doc, "Lead"));
    group(&mut b.doc, 1, set([folder]))?;
    b.doc.assign_vca(master, Some(1), true)?;
    (b.doc.tracks[master].mute, b.doc.tracks[master].gain) = (true, 0.5);
    b.render()?;
    let mut what = Duplicate {
        groups: false,
        automation: false,
        ..Default::default()
    };
    for automation in [false, true] {
        what.automation = automation;
        let folder = at(&b.doc, "All");
        b.doc.duplicate_tracks(&set([folder]), &what)?;
        b.render()?;
    }
    b.doc.delete_groups(&BTreeSet::from([1]), true)?;
    b.render()?;
    let folder = at(&b.doc, "All");
    assert!(!b.doc.have_aside(&set([folder]), false));
    assert!(b.doc.have_aside(&set([folder]), true));
    b.doc.delete_tracks(&set([folder]), false)?;
    b.render()?;
    let kick = at(&b.doc, "Kick.01");
    b.doc.set_active(&set([kick]), false)?;
    b.doc.set_hidden(&set([kick]), true)?;
    b.doc.set_color(&set([kick]), Some([1, 2, 3]))?;
    b.render()?;
    assert!(b.doc.have_aside(&set([kick]), false));
    let snare = at(&b.doc, "Snare");
    assert!(!b.doc.have_aside(&set([snare]), true));
    Ok(())
}

/// What the damaged group still holds must be refused where it would be lost.
#[test]
fn takes_with_a_number_fit_their_track() -> Result<()> {
    let mut b = bench()?;
    let two = at(&b.doc, "Two · L");
    b.doc.duplicate_take(two)?;
    b.doc.new_playlists(&set([two]), None, false)?;
    let take = b.doc.tracks.iter().position(|t| t.name.contains("Take"));
    let take = take.unwrap();
    assert!(!b.doc.is_aside(take) && b.doc.tracks[take].props.playlist.is_some());
    b.render()?;
    let whole = b.doc.clone();
    // One mono lane in the place of both sides.
    b.doc
        .tracks
        .remove(b.doc.sides(take).last().copied().unwrap());
    b.doc.tracks[take].take.as_mut().unwrap().side = 0;
    assert!(b.render().is_err() && b.doc.without_playlists().is_err());
    // Without a number it is an old take, which opens and is not offered.
    b.doc.tracks[take].props.playlist = None;
    b.render()?;
    assert_eq!(lists(&b.doc, two), ["Two", "Two.02"]);
    b.doc = whole;
    b.doc.step_playlists(&set([two]), true)?;
    Ok(())
}

#[test]
fn key_inputs_never_hear_a_playlist_aside() -> Result<()> {
    let mut b = bench()?;
    b.doc.bind_media(&b.path)?;
    b.doc.new_playlists(&set([0]), None, false)?;
    let snare = at(&b.doc, "Snare");
    // An old session can have a track called like it.
    b.doc.tracks[snare].name = "Kick".into();
    let bus = at(&b.doc, "Bus");
    let mut bass = track("Bass", vec![clip("K.wav", 0, 0, 1_000)]);
    let mut gate = Insert::new("gate");
    gate.key = Some("Kick".into());
    gate.params = [("threshold".to_owned(), -40.)].into();
    bass.inserts.push(gate);
    b.doc.tracks.insert(bus, bass);
    b.doc.save_new(&b.path)?;
    let mut plain = b.doc.clone();
    let lanes = set([plain.playlists(0)[0].lane]);
    plain.delete_playlists(0, &lanes)?;
    let keyed = b.render()?;
    let kept = std::mem::replace(&mut b.doc, plain.clone());
    assert_eq!(keyed, b.render()?);
    b.doc = kept;
    // Live inputs, prints of a track and AudioSuite find the same one.
    let bass = set([at(&b.doc, "Bass")]);
    assert_eq!(b.doc.key_sources(&bass), set([snare]));
    let (none, watch) = (Reserved::default(), Watch::default());
    let print = |doc: &Session, b: &mut Bench, name: &str| -> Result<Vec<u8>> {
        let bounce = Bounce {
            tracks: set([at(doc, "Bass")]),
            range: None,
            volume: true,
            pan: true,
            name: name.into(),
            folder: b.dir.path().into(),
            format: Default::default(),
            depth: Default::default(),
            flac: false,
        };
        let made = doc.bounce_tracks(&b.path, &mut b.pool, &bounce, &none, &watch)?;
        Ok(std::fs::read(&*made[0])?)
    };
    let doc = b.doc.clone();
    assert_eq!(print(&doc, &mut b, "a")?, print(&plain, &mut b, "b")?);
    let mut job = AudioSuite::new("gate");
    job.insert.key = Some("Kick".into());
    let progress = Progress::default();
    let target = |doc: &Session| Target {
        tracks: set([at(doc, "Bass")]),
        range: 0..1_000,
        clip: None,
    };
    let own = target(&b.doc);
    job.render(&b.doc, &b.path, &mut b.pool, &own, &progress)?;
    // Once only the playlist has the name, there is nothing to listen to.
    b.doc.tracks[snare].name = "Snare".into();
    let refused = job.render(&b.doc, &b.path, &mut b.pool, &own, &progress);
    assert!(refused.unwrap_err().to_string().contains("exactly one"));
    let folder = b.dir.path();
    let refused = job.preview(&b.doc, &b.path, &mut b.pool, &own, folder, &progress);
    assert!(refused.is_err() && b.render().is_err());
    // A key input that hears the other track is not moved by a switch.
    b.doc.tracks[snare].name = "Kick".into();
    show(&mut b.doc, "Kick.01", "Kick")?;
    let bass = &b.doc.tracks[at(&b.doc, "Bass")];
    assert_eq!(bass.inserts[0].key.as_deref(), Some("Kick"));
    Ok(())
}

#[test]
fn a_routing_folder_takes_playlists_along_without_outputs() -> Result<()> {
    let mut b = bench()?;
    b.doc.new_playlists(&set([0, 2]), None, false)?;
    let two = at(&b.doc, "Two.01 · L");
    b.doc
        .move_to_new_folder(&set([0, two]), "Band", true, true)?;
    b.render()?;
    for (track, playlist) in [("Kick.01", "Kick"), ("Two.01 · L", "Two")] {
        let i = at(&b.doc, track);
        for lane in b.doc.playlists(i) {
            let t = &b.doc.tracks[lane.lane];
            assert_eq!(t.routing.output.is_some(), !lane.aside);
            assert_eq!(t.props.within, b.doc.tracks[i].props.within);
        }
        show(&mut b.doc, track, playlist)?;
        let main = &b.doc.tracks[i];
        assert_eq!(main.routing.output.as_deref(), Some("Band"));
        assert!(!main.clips.is_empty());
    }
    b.render()?;
    Ok(())
}

#[test]
fn a_playlist_made_for_a_group_takes_no_side_of_another_name() -> Result<()> {
    let mut b = bench()?;
    b.doc.new_playlists(&set([0]), None, false)?;
    show(&mut b.doc, "Kick.01", "Kick")?;
    let snare = at(&b.doc, "Snare");
    b.doc.tracks[snare].name = "Two.01 · L".into();
    let two = at(&b.doc, "Two · L");
    group(&mut b.doc, 1, set([0, two]))?;
    show(&mut b.doc, "Kick", "Kick.01")?;
    let unique = |doc: &Session| {
        let mut names = doc.tracks.iter().map(|t| &t.name).collect::<Vec<_>>();
        names.sort();
        names.windows(2).all(|n| n[0] != n[1])
    };
    assert!(unique(&b.doc), "{:?}", rows(&b.doc));
    // New and Duplicate go on to a number that is free for both sides.
    for copy in [false, true] {
        let mut b = bench()?;
        b.doc.tracks[1].name = "Two.01 · R".into();
        group(&mut b.doc, 1, set([0, 2]))?;
        b.doc.new_playlists(&set([0]), None, copy)?;
        assert_eq!(rows(&b.doc)[0], "Kick.02");
        assert_eq!(rows(&b.doc)[2..4], ["Two.02 · L", "Two.02 · R"]);
        assert!(unique(&b.doc));
    }
    // Two tracks of a group can make up one name between them.
    let mut b = bench()?;
    b.doc.tracks[1].name = "Kick.07".into();
    group(&mut b.doc, 1, set([0, 1]))?;
    b.doc.new_playlists(&set([0]), None, false)?;
    assert_eq!(rows(&b.doc)[..2], ["Kick.08", "Kick.07.08"]);
    assert!(unique(&b.doc));
    Ok(())
}

#[test]
fn labels_never_meet_a_real_name() -> Result<()> {
    let mut b = bench()?;
    for _ in 0..3 {
        b.doc.new_playlists(&set([0]), None, true)?;
    }
    for (n, name) in ["Room", "Room", "Room (1)"].into_iter().enumerate() {
        let lane = b.doc.playlists(0)[n].lane;
        b.doc.tracks[lane].name = name.into();
    }
    let labels = lists(&b.doc, 0);
    assert_eq!(labels, ["Room (2)", "Room (3)", "Room (1)", "Kick.03"]);
    let named = b.doc.without_playlists()?.1;
    let named = named.into_iter().map(|n| n.1[1].clone());
    assert_eq!(named.collect::<Vec<_>>(), labels[..3]);
    Ok(())
}

#[test]
fn a_track_is_plain_again_whatever_took_its_last_take() -> Result<()> {
    let mut b = bench()?;
    b.doc.new_playlists(&set([0]), Some("Best"), true)?;
    b.doc.duplicate_take(0)?;
    let lanes = b.doc.playlists(0).into_iter().filter(|l| l.aside);
    let lanes = lanes.map(|l| l.lane).collect();
    b.doc.delete_playlists(0, &lanes)?;
    assert_eq!(b.doc.tracks[0].props.playlist, Some(1));
    b.doc.save_new(&b.path)?;
    let take = at(&b.doc, "Best · Take 2");
    let plain = |doc: &Session| {
        let best = &doc.tracks[at(doc, "Best")];
        (best.take, best.props.playlist) == (None, None)
            && doc.playlist_name(at(doc, "Best")).unwrap() == "Best.01"
    };
    let mut deleted = b.doc.clone();
    deleted.delete_tracks(&set([take]), false)?;
    assert!(plain(&deleted));
    // The pair beside it keeps its link.
    let two = at(&deleted, "Two · L");
    assert_eq!(deleted.linked([two]).len(), 2);
    let commit = Commit {
        tracks: set([take]),
        up_to: None,
        range: None,
        consolidate: false,
        volume: false,
        pan: false,
        sends: true,
        groups: true,
        after_last: false,
        source: CommitSource::Delete,
    };
    let (none, watch) = (Reserved::default(), Watch::default());
    b.doc.select_take(take)?;
    b.doc
        .commit_tracks(&b.path, &mut b.pool, &commit, &none, &watch)?;
    assert!(plain(&b.doc));
    b.render()?;
    Ok(())
}
/// The Clip List goes by what the user has, and loses nothing with a playlist.
#[test]
fn the_clip_list_knows_playlists_aside() -> Result<()> {
    let b = bench()?;
    let kick = |doc: &Session| {
        let list = doc.clip_list().into_iter();
        let mut own = list.filter(|(row, _)| row.name == "K" && row.frames == 600);
        let (row, listed) = own.next().expect("the clip is in the list");
        assert!(own.next().is_none());
        (row, listed.spots.len(), listed.is_used())
    };
    let before = b.doc.clone();
    assert_eq!((kick(&before).1, kick(&before).2), (1, true));
    // It goes aside with its playlist, and is used by that alone.
    let mut doc = before.clone();
    doc.new_playlists(&BTreeSet::from([0]), None, false)?;
    doc.keep_listed(&before);
    let (row, spots, used) = kick(&doc);
    assert!(spots == 0 && used && doc.loose.is_empty());
    assert_eq!(doc.remove_listed(&BTreeSet::from([row.clone()])), 0);
    // Another name reaches it there.
    let mut named = doc.clone();
    let rows = named.rename_listed(&[(row, "Boom".into())].into())?;
    assert!(rows.len() == 1 && rows.iter().all(|r| r.name == "Boom"));
    // It stays in the list when its playlist is deleted.
    let had = doc.clone();
    let lane = doc.playlists(0).iter().find(|p| p.aside).unwrap().lane;
    doc.delete_playlists(0, &BTreeSet::from([lane]))?;
    doc.keep_listed(&had);
    let (_, spots, used) = kick(&doc);
    assert!(spots == 0 && !used && doc.loose.len() == 1);
    Ok(())
}
