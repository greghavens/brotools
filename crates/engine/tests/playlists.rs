//! The playlists of audio tracks, through the public API.
use brotools_engine::{
    Attribute, Clip, Clips, Duplicate, Fades, GainPoint, Group, History, MediaPool, Reserved,
    Result, Session, Take, Track, Watch, plugins::Insert,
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
        assert_eq!(refused.is_err(), name != "Two", "{name}");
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

#[test]
fn both_sides_of_a_pair_switch_together() -> Result<()> {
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
    assert!(b.doc.delete_playlists(&set([0])).is_err());
    let before = b.doc.clone();
    b.doc.delete_playlists(&set([lane]))?;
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
    b.doc
        .delete_playlists(&set([b.doc.playlists(two)[0].lane]))?;
    assert_eq!(b.doc.tracks.len(), count - 2);
    assert_eq!(b.doc.linked([two]).len(), 2);
    b.render()?;
    Ok(())
}

#[test]
fn takes_that_show_are_playlists_as_well() -> Result<()> {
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
    assert_eq!(b.doc.tracks[first].props.playlist, 0);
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
    let named = names.iter().map(|n| [&*n[0], &*n[1]]).collect::<Vec<_>>();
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
