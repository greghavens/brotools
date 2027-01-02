//! Takes on a simulated interface in virtual time. No device is ever opened.
use super::*;
use brotools_engine::{Input, Pan, Track};
use listen::{Ear, Intake};
use multitrack::tests::{Rig, backing, signal, time};
use stage::Stage;
use std::{cell::RefCell, ops::Range, rc::Rc};

#[path = "dynamic_tests.rs"]
mod dynamic;
#[path = "event_list_take_tests.rs"]
mod event_list_take;
#[path = "hosted_tests.rs"]
mod hosted_tests;
#[path = "keylive_tests.rs"]
mod keys;
#[path = "linking_tests.rs"]
mod linking_tests;

const RATE: u32 = 48000;
/// Both callbacks.
type Ends = (Option<Stage>, Option<Intake>);
struct Desk {
    studio: Studio,
    ctx: egui::Context,
    rig: Rig,
    ends: Rc<RefCell<Ends>>,
    /// What the backing track plays.
    music: Vec<[f32; 2]>,
    dir: tempfile::TempDir,
}
impl Desk {
    /// Four inputs, the first two cabled to the outputs. Kick hears the music
    /// through the cable, Snare and Keys take the others.
    fn new() -> Result<Self> {
        let dir = tempfile::tempdir()?;
        let (music, _) = backing(dir.path(), RATE, RATE as usize)?;
        let path = dir.path().join("Backing.brotools");
        let mut doc = Session::stems(&path, &[dir.path().join("Backing.wav")])?;
        let input = |first, stereo| Some(Input { first, stereo });
        let pan = |left, right| {
            Some(Pan {
                left,
                right,
                center: 0.,
            })
        };
        for (name, input, pan) in [
            ("Kick", input(0, false), pan(0., None)),
            ("Snare", input(3, false), pan(0., None)),
            ("Keys: L/R", input(2, true), pan(-1., Some(1.))),
        ] {
            let mut track = Track::auxiliary(name.into());
            track.routing.auxiliary = false;
            (track.input, track.pan) = (input, pan);
            // Nothing of the inputs may find its way back into the cable.
            track.mute = true;
            doc.tracks.push(track);
        }
        doc.save_new(&path)?;
        let mut studio = Studio::default();
        studio.run(Action::Open(path))?;
        let ends = Rc::<RefCell<Ends>>::default();
        let (stage, intake) = (ends.clone(), ends.clone());
        let output = move |_: &hear::Route| {
            let (out, new) = Out::prepare("one".into(), 4, 0);
            stage.borrow_mut().0 = Some(new);
            Ok(out)
        };
        let input = move |_: &hear::Want, list: &[Inputs], out: &mut Out| {
            let (ear, new) = Ear::prepare("one".into(), list, 4, RATE, out)?;
            intake.borrow_mut().1 = Some(new);
            Ok(ear)
        };
        studio.ears.ports = Some(hear::Ports {
            output: Box::new(output),
            input: Box::new(input),
        });
        Ok(Self {
            studio,
            ctx: egui::Context::default(),
            rig: Rig::new(4, RATE, 256),
            ends,
            music,
            dir,
        })
    }
    fn arm(&mut self, tracks: &[usize]) {
        for &i in tracks {
            self.studio.arm(i, arm::Press::Record(arm::Reach::One));
        }
    }
    fn record(&mut self) -> Result<()> {
        self.rig = Rig::new(4, RATE, 256);
        self.studio.record()
    }
    fn poll(&mut self) {
        let studio = &mut self.studio;
        let _ = self
            .ctx
            .run(Default::default(), |ctx| studio.poll_playback(ctx));
    }
    /// Both callbacks, then a frame of the window.
    fn step(&mut self, blocks: usize) {
        for _ in 0..blocks {
            self.turn();
            self.poll();
        }
    }
    /// Only the callbacks. Returns the loudest sample.
    fn turn(&mut self) -> f32 {
        let mut most = 0f32;
        {
            let ends = self.ends.clone();
            let mut ends = ends.borrow_mut();
            let (stage, intake) = &mut *ends;
            self.rig.turn(
                |out, time, now| {
                    if let Some(stage) = stage {
                        stage.render(out, time, now);
                    }
                    most = out.iter().fold(most, |m, x| m.max(x.abs()));
                },
                |data, now, late| {
                    if let Some(intake) = intake {
                        intake.push(data, now, late);
                    }
                },
            );
        }
        most
    }
    /// Until the take has its place.
    fn land(&mut self) {
        let since = Instant::now();
        while self.studio.tape.live.is_some() {
            assert!(since.elapsed() < Duration::from_secs(20));
            self.step(1);
            thread::sleep(Duration::from_millis(1));
        }
    }
    /// The same, without any callback.
    fn wait(&mut self) {
        let since = Instant::now();
        while self.studio.tape.live.is_some() {
            assert!(since.elapsed() < Duration::from_secs(20));
            self.poll();
            thread::sleep(Duration::from_millis(1));
        }
    }
    fn clips(&self, track: usize) -> &[Clip] {
        &self.studio.doc.as_ref().unwrap().tracks[track].clips
    }
    fn audio(&self, clip: &Clip) -> Vec<f32> {
        let mut wav = brotools_engine::open_audio(&self.dir.path().join(&clip.media)).unwrap();
        let wide = u64::from(wav.spec().channels);
        let all = wav.samples::<f32>().map(|s| s.unwrap());
        all.skip((clip.offset * wide) as usize)
            .take((clip.frames * wide) as usize)
            .collect()
    }
}

#[test]
fn a_take_lands_on_every_armed_track_in_time_with_the_session() -> Result<()> {
    let mut desk = Desk::new()?;
    desk.arm(&[1, 2, 3]);
    desk.studio.cursor = 5000;
    desk.record()?;
    desk.step(60);
    let live = desk.studio.tape.live.as_ref().unwrap();
    assert!(live.at > 15_000 && desk.studio.cursor == live.at);
    assert!(live.lanes[2].loud.iter().any(|l| l[0] > 0. && l[1] > l[0]));
    assert!(desk.studio.meters.strips[3].level[0][0] > 0.);
    assert_eq!(desk.studio.meters.strips[3].level[1], [0.; 2]);
    desk.studio.run(Action::Play)?;
    desk.land();
    assert_eq!(desk.studio.status, "Recorded 3 tracks");
    let kick = desk.clips(1)[0].clone();
    assert_eq!((desk.clips(1).len(), kick.start), (1, 5000));
    assert!(kick.frames > 10_000 && kick.media.ends_with("Audio Files/Kick_01.wav"));
    // The cable brought back exactly what the session played there.
    let music = desk.music[5000..].iter().map(|m| m[0]);
    let taken = desk.audio(&kick);
    assert!(
        taken
            .iter()
            .zip(music)
            .skip(500)
            .take(9000)
            .all(|(a, b)| *a == b)
    );
    for (i, channels) in [(2, vec![3]), (3, vec![2, 3])] {
        let clip = &desk.clips(i)[0];
        assert_eq!(
            (clip.start, clip.offset, clip.frames),
            (5000, kick.offset, kick.frames)
        );
        let wanted = (0..clip.frames).flat_map(|n| {
            channels
                .iter()
                .map(move |c| signal(*c, (clip.offset + n) as usize))
        });
        assert!(desk.audio(clip).into_iter().eq(wanted));
    }
    assert!(
        desk.clips(3)[0]
            .media
            .ends_with("Audio Files/Keys_ L_R_01.wav")
    );
    // One step takes all of it back, and the files stay.
    desk.studio.run(Action::Undo(false))?;
    assert!((1..4).all(|i| desk.clips(i).is_empty()));
    assert!(desk.dir.path().join("Audio Files/Kick_01.wav").exists());
    Ok(())
}
#[test]
fn a_stereo_track_records_a_file_for_each_side_without_interleaving() -> Result<()> {
    let mut desk = Desk::new()?;
    let folder = desk.dir.path().join("Audio Files");
    std::fs::create_dir(&folder)?;
    // One side of this name is taken, so neither gets it.
    std::fs::write(folder.join("Keys_ L_R_01.R.wav"), b"other")?;
    desk.studio
        .run(Action::Command(edits::Command::Interleaved(false)))?;
    desk.arm(&[2, 3]);
    desk.studio.cursor = 5000;
    desk.record()?;
    desk.step(60);
    desk.studio.run(Action::Play)?;
    desk.land();
    assert_eq!(desk.studio.status, "Recorded 2 tracks");
    assert_eq!((desk.clips(2).len(), desk.clips(3).len()), (1, 1));
    // A mono track stays as it was.
    let snare = &desk.clips(2)[0];
    assert!(snare.right.is_none() && snare.media.ends_with("Snare_01.wav"));
    let keys = desk.clips(3)[0].clone();
    let right = keys.right.clone().unwrap();
    assert!(keys.media.ends_with("Keys_ L_R_02.L.wav"));
    assert!(right.media.ends_with("Keys_ L_R_02.R.wav"));
    assert!(keys.sha256.is_some() && right.sha256.is_some());
    assert_eq!((keys.start, keys.offset), (5000, snare.offset));
    let other = Clip {
        media: right.media.clone(),
        ..keys.clone()
    };
    for (clip, c) in [(&keys, 2), (&other, 3)] {
        let wanted = (0..clip.frames).map(|n| signal(c, (clip.offset + n) as usize));
        assert!(desk.audio(clip).into_iter().eq(wanted));
    }
    desk.studio.run(Action::Undo(false))?;
    assert!(desk.clips(3).is_empty() && folder.join("Keys_ L_R_02.R.wav").exists());
    Ok(())
}
#[test]
fn a_session_set_to_aiff_records_in_aiff() -> Result<()> {
    let mut desk = Desk::new()?;
    let to = brotools_engine::Container::Aiff;
    desk.studio
        .run(Action::Command(edits::Command::Container(to)))?;
    desk.studio
        .run(Action::Command(edits::Command::Interleaved(false)))?;
    desk.arm(&[2, 3]);
    desk.record()?;
    desk.step(60);
    desk.studio.run(Action::Play)?;
    desk.land();
    assert_eq!(desk.studio.status, "Recorded 2 tracks");
    let snare = desk.clips(2)[0].clone();
    let keys = desk.clips(3)[0].clone();
    assert!(snare.media.ends_with("Snare_01.aif"));
    assert!(keys.media.ends_with("Keys_ L_R_01.L.aif"));
    assert!(keys.right.unwrap().media.ends_with("Keys_ L_R_01.R.aif"));
    let wanted = (0..snare.frames).map(|n| signal(3, (snare.offset + n) as usize));
    assert!(desk.audio(&snare).into_iter().eq(wanted));
    Ok(())
}
#[test]
fn a_selection_sets_the_range_and_a_second_take_replaces_only_that() -> Result<()> {
    let mut desk = Desk::new()?;
    desk.arm(&[1]);
    desk.record()?;
    desk.step(80);
    desk.studio.run(Action::Stop)?;
    desk.land();
    let first = desk.clips(1)[0].clone();
    let mut span = tools::Span::new(1, 4000);
    span.extend(1, 9000);
    desk.studio.span = Some(span);
    desk.record()?;
    desk.land();
    assert_eq!(desk.studio.status, "Recorded 1 track");
    let mut clips = desk.clips(1).to_vec();
    clips.sort_by_key(|c| c.start);
    let places = clips
        .iter()
        .map(|c| (c.start, c.frames))
        .collect::<Vec<_>>();
    assert_eq!(
        places,
        [(0, 4000), (4000, 5000), (9000, first.frames - 9000)]
    );
    assert!(clips[1].media.ends_with("Kick_02.wav"));
    assert!(clips[0].media == first.media && clips[2].media == first.media);
    let music = desk.music[4000..9000].iter().map(|m| m[0]);
    assert!(
        desk.audio(&clips[1])
            .into_iter()
            .zip(music)
            .skip(500)
            .all(|(a, b)| a == b)
    );
    Ok(())
}
#[test]
fn a_destructive_take_goes_into_a_new_file_with_the_old_recording() -> Result<()> {
    follow_recordings()?;
    punch_live_pitch()?;
    punch_live_pair()?;
    follow_shared_warps()?;
    follow_rendered_warp()?;
    let mut desk = Desk::new()?;
    // One mono track, and a stereo one with a file for each side.
    desk.studio.doc.as_mut().unwrap().split_stereo = true;
    desk.arm(&[1, 3]);
    desk.record()?;
    desk.step(80);
    desk.studio.run(Action::Stop)?;
    desk.land();
    // Moved, so that the second take differs from what lies there.
    for track in [1, 3] {
        desk.studio.doc.as_mut().unwrap().tracks[track].clips[0].start = 3000;
    }
    let first = [1, 3].map(|t| desk.clips(t)[0].clone());
    let old = first.each_ref().map(|c| desk.audio(c));
    desk.studio.tape.follow_destructive = true;
    desk.studio.tape.retire_destructive = true;
    let make = |name: &str| -> Result<brotools_engine::NewFile> {
        let path = desk.dir.path().join(name);
        let file = std::fs::File::create_new(&path)?;
        Ok(brotools_engine::NewFile::made(path, Some(file)))
    };
    let mut made = overwrite::Made::default();
    made.originals.push(make("raw.wav")?);
    assert!(made.retire().is_empty() && made.originals[0].exists());
    made.used.set(true);
    assert!(!made.retire().is_empty() && made.originals[0].exists());
    made.files.push(make("kept.wav")?);
    assert!(made.retire().is_empty());
    assert!(!made.originals[0].exists() && made.files[0].exists());
    made.originals = vec![make("another.wav")?];
    std::fs::write(&*made.files[0], b"changed replacement")?;
    assert!(!made.retire().is_empty() && made.originals[0].exists());
    made.files = vec![make("verified.wav")?];
    made.originals = vec![make("changed.wav")?];
    std::fs::write(&*made.originals[0], b"new content")?;
    assert!(!made.retire().is_empty());
    assert_eq!(std::fs::read(&*made.originals[0])?, b"new content");
    let mut copy = first[0].clone();
    copy.start = 0;
    copy.offset = 3000;
    copy.frames = 900;
    let mut locked = copy.clone();
    locked.props.lock.edit = true;
    desk.studio.doc.as_mut().unwrap().loose = vec![copy.clone(), locked.clone()];
    let mut span = tools::Span::new(1, 5000);
    span.extend(1, 9000);
    desk.studio.span = Some(span);
    desk.studio.tape.mode = live::Mode::Destructive;
    desk.record()?;
    desk.land();
    assert_eq!(desk.studio.status, "Recorded 2 tracks");
    for (n, track) in [1, 3].into_iter().enumerate() {
        let [clip] = desk.clips(track) else {
            panic!("one clip")
        };
        let place = |c: &Clip| (c.start, c.offset, c.frames);
        assert_eq!(place(clip), place(&first[n]));
        assert!(clip.media != first[n].media);
        assert_eq!(clip.right.is_some(), track == 3);
        let now = desk.audio(clip);
        assert!(now[..2000] == old[n][..2000] && now[6000..] == old[n][6000..]);
        assert!(now[2000..6000] != old[n][2000..6000]);
        assert!(desk.audio(&first[n]) == old[n]);
    }
    let loose = &desk.studio.doc.as_ref().unwrap().loose;
    assert_eq!(loose[0].media, desk.clips(1)[0].media);
    assert_eq!((loose[0].offset, loose[0].frames), (3000, 900));
    assert_eq!(loose[1], locked);
    let music = desk.music[5500..9000].iter().map(|m| m[0]);
    let now = desk.audio(&desk.clips(1)[0]);
    assert!(now[2500..6000].iter().copied().eq(music));
    desk.studio.run(Action::Undo(false))?;
    assert_eq!([1, 3].map(|t| desk.clips(t)[0].clone()), first);
    assert_eq!(desk.studio.doc.as_ref().unwrap().loose[0], copy);
    // Past the end it makes the clip longer.
    let end = first[0].start + first[0].frames;
    // Recording at the exact final boundary appends without changing
    // either source file. Another clip at the cursor always takes priority.
    let mut changed = desk.studio.doc.clone().unwrap();
    let mut next = first[0].clone();
    next.start = end + 1;
    changed.tracks[1].clips.push(next.clone());
    assert!(overwrite::under(&changed, &[1].into(), end).is_empty());
    next.start = end;
    changed.tracks[1].clips[1] = next.clone();
    assert_eq!(overwrite::under(&changed, &[1].into(), end)[&1], next);
    changed.tracks[1].clips[1] = first[0].clone();
    assert!(overwrite::under(&changed, &[1].into(), end).is_empty());
    changed.tracks[1].clips.pop();
    changed.tracks[1].clips[0].props.lock.time = true;
    assert!(overwrite::under(&changed, &[1].into(), end).is_empty());
    // The rig captures a short tail beyond the requested stop. Extend
    // these two placements to their actual file ends for the append.
    let original = desk.studio.doc.clone().unwrap();
    {
        let mut session = original.clone();
        for t in [1, 3] {
            let c = &mut session.tracks[t].clips[0];
            let total = brotools_engine::open_audio(&desk.dir.path().join(&c.media))?.duration();
            c.frames = u64::from(total) - c.offset;
        }
        desk.studio
            .refresh(session, desk.studio.path.clone(), desk.studio.pool.clone())?;
        let first = [1, 3].map(|t| desk.clips(t)[0].clone());
        let old = first.each_ref().map(|c| desk.audio(c));
        let end = first[0].start + first[0].frames;
        desk.studio.span = Some(tools::Span::over(1..=1, &(end..end + 2000)));
        desk.record()?;
        desk.land();
        for (i, t) in [1, 3].into_iter().enumerate() {
            let [joined] = desk.clips(t) else {
                panic!("append failed: {}", desk.studio.status)
            };
            assert_eq!(
                (joined.start, joined.frames),
                (first[i].start, first[i].frames + 2000)
            );
            assert_ne!(joined.media, first[i].media);
            assert_eq!(joined.right.is_some(), t == 3);
            let samples = desk.audio(joined);
            assert_eq!(&samples[..old[i].len()], old[i].as_slice());
            assert_eq!(desk.audio(&first[i]), old[i]);
            if t == 1 {
                assert!(
                    samples[old[i].len() + 500..]
                        .iter()
                        .copied()
                        .eq(desk.music[end as usize + 500..end as usize + 2000]
                            .iter()
                            .map(|x| x[0]))
                );
            }
        }
        desk.studio.run(Action::Undo(false))?;
        assert_eq!([1, 3].map(|t| desk.clips(t)[0].clone()), first);
    }
    desk.studio
        .refresh(original, desk.studio.path.clone(), desk.studio.pool.clone())?;
    let mut span = tools::Span::new(1, end - 1000);
    span.extend(1, end + 2000);
    desk.studio.span = Some(span);
    desk.record()?;
    desk.land();
    let [clip] = desk.clips(1) else {
        panic!("one clip")
    };
    assert_eq!((clip.start, clip.frames), (3000, first[0].frames + 2000));
    desk.studio.run(Action::Undo(false))?;
    // A shorter trim must not overwrite its hidden tail.
    desk.studio.doc.as_mut().unwrap().tracks[1].clips[0].frames -= 1000;
    desk.studio.span = Some(tools::Span::over(1..=1, &(end - 1000..end)));
    desk.record()?;
    desk.land();
    assert_eq!(desk.clips(1).len(), 2);
    assert!(
        desk.clips(1)
            .iter()
            .any(|c| c.media == first[0].media && c.frames == first[0].frames - 1000)
    );
    assert_eq!(desk.audio(&first[0]), old[0]);
    Ok(())
}
fn follow_rendered_warp() -> Result<()> {
    use brotools_engine::{Elastic, WarpEdit};
    let mut desk = Desk::new()?;
    desk.arm(&[1]);
    desk.record()?;
    desk.step(80);
    desk.studio.run(Action::Stop)?;
    desk.land();
    let mono = desk.clips(1)[0].clone();
    let mut doc = desk.studio.doc.clone().unwrap();
    doc.tracks[2].clips = vec![mono.clone()];
    doc.set_elastic(&[2].into(), Some(Elastic::Monophonic))?;
    let edit = WarpEdit::Envelope(200, mono.frames, Some(0));
    doc.warp_clips(
        &desk.studio.path,
        &mut Default::default(),
        &[((2, 0), edit)],
        &Default::default(),
        &Default::default(),
    )?;
    let original = doc.tracks[2].clips[0].clone();
    doc.new_playlists(&[2].into(), None, true)?;
    let alternate = doc
        .playlists(2)
        .into_iter()
        .find(|l| l.lane != 2)
        .unwrap()
        .lane;
    let mut listed = original.clone();
    listed.props.name = Some("Printed trim".into());
    listed.offset += 128;
    listed.frames -= 128;
    doc.loose = vec![listed.clone()];
    let mut locked = original.clone();
    locked.start += locked.frames;
    locked.props.lock.edit = true;
    doc.tracks[2].clips.push(locked.clone());
    let path = desk.dir.path().join(&original.media);
    let bytes = std::fs::read(&path)?;
    doc.tracks[1].clips[0].start = 3000;
    desk.studio
        .refresh(doc, desk.studio.path.clone(), desk.studio.pool.clone())?;
    let before = desk.studio.doc.clone();
    desk.studio.tape.mode = live::Mode::Destructive;
    desk.studio.tape.follow_destructive = true;
    desk.studio.span = Some(tools::Span::over(1..=1, &(5000..9000)));
    desk.record()?;
    desk.land();
    let now = desk.studio.doc.as_ref().unwrap();
    let fresh = &desk.clips(1)[0];
    let updated = &desk.clips(2)[0];
    assert_ne!(fresh.media, mono.media);
    overwrite::Rendered::check_refusals(before.as_ref().unwrap(), fresh, &desk.studio.path)?;
    assert_ne!(updated.media, original.media, "{}", desk.studio.status);
    let map = updated.props.warp.as_ref().unwrap();
    assert!(map.live.is_none());
    assert_eq!(map.media, fresh.media);
    assert_eq!(map.sha256, fresh.sha256);
    assert_eq!(map.marks, original.props.warp.as_ref().unwrap().marks);
    assert_eq!((map.cents, map.formants), (200, Some(0)));
    assert_eq!(desk.clips(2)[1], locked);
    assert!(now.is_aside(alternate));
    assert_eq!(desk.clips(alternate)[0].media, updated.media);
    assert_eq!(desk.clips(alternate)[0].props.warp, updated.props.warp);
    assert_eq!(now.loose[0].media, updated.media);
    assert_eq!(now.loose[0].sha256, updated.sha256);
    assert_eq!(now.loose[0].props.name, listed.props.name);
    assert_eq!(
        (now.loose[0].offset, now.loose[0].frames),
        (listed.offset, listed.frames)
    );
    let mut expected = now.clone();
    let mut source = fresh.clone();
    source.start = mono.start;
    expected.tracks[2].clips = vec![source];
    expected.warp_clips(
        &desk.studio.path,
        &mut Default::default(),
        &[((2, 0), edit)],
        &Default::default(),
        &Default::default(),
    )?;
    assert!(desk.audio(updated) == desk.audio(&expected.tracks[2].clips[0]));
    let save = desk.dir.path().join("Reprinted.brotools");
    now.save_new(&save)?;
    assert_eq!(Session::load(&save)?, *now);
    assert_eq!(std::fs::read(&path)?, bytes);
    let after = now.clone();
    desk.studio.run(Action::Undo(false))?;
    assert_eq!(desk.studio.doc, before);
    desk.studio.run(Action::Undo(true))?;
    assert_eq!(desk.studio.doc, Some(after));
    Ok(())
}

fn punch_live_pair() -> Result<()> {
    use brotools_engine::{Elastic, WarpEdit};
    let mut desk = Desk::new()?;
    split_pair(&mut desk)?;
    desk.arm(&[1]);
    desk.record()?;
    desk.step(80);
    desk.studio.run(Action::Stop)?;
    desk.land();
    let mut doc = desk.studio.doc.clone().unwrap();
    let tracks = [1, 2].into();
    let length = doc.tracks[1].clips[0].frames;
    doc.set_elastic(&tracks, Some(Elastic::Monophonic))?;
    doc.stretch_live(&tracks, true)?;
    doc.warp_clips(
        &desk.studio.path,
        &mut Default::default(),
        &[((1, 0), WarpEdit::Tune(110, length + 700))],
        &Default::default(),
        &Default::default(),
    )?;
    let both = [1, 2].into();
    assert_eq!(overwrite::under(&doc, &both, 3000).len(), 2);
    assert!(overwrite::under(&doc, &[1].into(), 3000).is_empty());
    let mut protected = doc.clone();
    protected.tracks[2].clips[0].props.lock.time = true;
    assert!(overwrite::under(&protected, &both, 3000).is_empty());
    let mut offline = doc.clone();
    offline.stretch_live(&tracks, false)?;
    let files = offline.process_clips(
        &desk.studio.path,
        &mut Default::default(),
        &[(1, 0)],
        &Default::default(),
        &Default::default(),
    )?;
    let expected = [1, 2].map(|i| desk.audio(&offline.tracks[i].clips[0]));
    let _ = brotools_engine::discard(&files, "".into());
    desk.studio
        .refresh(doc, desk.studio.path.clone(), desk.studio.pool.clone())?;
    let before = desk.studio.doc.clone();
    desk.studio.tape.mode = live::Mode::Destructive;
    desk.studio.span = Some(tools::Span::over(1..=2, &(3000..9000)));
    desk.record()?;
    desk.land();
    for (side, prior) in expected.iter().enumerate() {
        let clips = desk.clips(side + 1);
        assert_eq!(clips.len(), 1, "{}", desk.studio.status);
        assert!(clips[0].props.warp.is_none());
        let audio = desk.audio(&clips[0]);
        assert_eq!(&audio[..3000], &prior[..3000]);
        assert_eq!(&audio[9000..], &prior[9000..]);
        assert_ne!(&audio[3000..9000], &prior[3000..9000]);
    }
    desk.studio.run(Action::Undo(false))?;
    assert_eq!(desk.studio.doc, before);
    Ok(())
}

fn punch_live_pitch() -> Result<()> {
    use brotools_engine::{Elastic, WarpEdit};
    let mut desk = Desk::new()?;
    desk.arm(&[1]);
    desk.record()?;
    desk.step(80);
    desk.studio.run(Action::Stop)?;
    desk.land();
    let source = desk.clips(1)[0].clone();
    let raw = desk.audio(&source);
    let mut live = desk.studio.doc.clone().unwrap();
    let tracks = [1].into();
    live.set_elastic(&tracks, Some(Elastic::Monophonic))?;
    live.stretch_live(&tracks, true)?;
    live.warp_clips(
        &desk.studio.path,
        &mut Default::default(),
        &[((1, 0), WarpEdit::Tune(150, source.frames + 3000))],
        &Default::default(),
        &Default::default(),
    )?;
    let stretch = &live.tracks[1].clips[0];
    let warp = stretch.props.warp.as_ref().unwrap();
    assert!(warp.live.is_some());
    assert_eq!(warp.media, source.media);
    assert_eq!(warp.sha256, source.sha256);
    assert_eq!(stretch.frames, source.frames + 3000);
    let mut printed = live.clone();
    printed.stretch_live(&tracks, false)?;
    let files = printed.process_clips(
        &desk.studio.path,
        &mut Default::default(),
        &[(1, 0)],
        &Default::default(),
        &Default::default(),
    )?;
    let expected = desk.audio(&printed.tracks[1].clips[0]);
    let scratch = desk.dir.path().join(&printed.tracks[1].clips[0].media);
    assert_eq!(expected.len(), raw.len() + 3000);
    let _ = brotools_engine::discard(&files, "".into());
    assert!(!scratch.exists());
    desk.studio.refresh(
        live.clone(),
        desk.studio.path.clone(),
        desk.studio.pool.clone(),
    )?;
    let prior = desk.studio.doc.clone();
    desk.studio.tape.mode = live::Mode::Destructive;
    desk.studio.span = Some(tools::Span::over(1..=1, &(3000..9000)));
    desk.record()?;
    desk.land();
    assert_eq!(desk.clips(1).len(), 1, "{}", desk.studio.status);
    let clip = &desk.clips(1)[0];
    assert!(clip.props.warp.is_none());
    let audio = desk.audio(clip);
    assert_eq!(&audio[..3000], &expected[..3000]);
    assert_ne!(&audio[3000..9000], &expected[3000..9000]);
    assert_eq!(&audio[9000..], &expected[9000..]);
    assert_eq!(desk.audio(&source), raw);
    assert!(!scratch.exists(), "the temporary print survived the punch");
    desk.studio.run(Action::Undo(false))?;
    assert_eq!(desk.studio.doc, prior);
    Ok(())
}

fn follow_shared_warps() -> Result<()> {
    use brotools_engine::{Elastic, Take, WarpEdit};
    let mut desk = Desk::new()?;
    desk.studio.doc.as_mut().unwrap().split_stereo = true;
    desk.arm(&[3]);
    desk.record()?;
    desk.step(80);
    desk.studio.run(Action::Stop)?;
    desk.land();
    let pair = desk.clips(3)[0].clone();
    let r = pair.right.clone().unwrap();
    let original = pair
        .files()
        .map(|(p, _)| std::fs::read(desk.dir.path().join(p)))
        .collect::<std::io::Result<Vec<_>>>()?;
    let mut doc = desk.studio.doc.clone().unwrap();
    let tracks = [1, 2].into();
    doc.set_elastic(&tracks, Some(Elastic::Monophonic))?;
    doc.stretch_live(&tracks, true)?;
    doc.tracks[1].clips = vec![pair.clone()];
    let tune = |doc: &mut Session| -> Result<()> {
        let files = doc.warp_clips(
            &desk.studio.path,
            &mut Default::default(),
            &[((1, 0), WarpEdit::Tune(150, pair.frames))],
            &Default::default(),
            &Default::default(),
        )?;
        assert!(files.is_empty());
        Ok(())
    };
    tune(&mut doc)?;
    let wide = doc.tracks[1].clips.remove(0);
    let mut locked = wide.clone();
    locked.props.lock.time = true;
    doc.loose = vec![wide.clone(), locked.clone()];
    for i in [1, 2] {
        let mut c = pair.clone();
        c.right = None;
        if i == 2 {
            c.media = r.media.clone();
            c.sha256 = r.sha256.clone();
        }
        doc.tracks[i].take = Some(Take {
            group: 7,
            lane: 0,
            side: i as u8,
        });
        doc.tracks[i].clips = vec![c];
    }
    tune(&mut doc)?;
    let live = doc;
    for rendered in [false, true] {
        let mut doc = live.clone();
        if rendered {
            doc.stretch_live(&tracks, false)?;
            let files = doc.process_clips(
                &desk.studio.path,
                &mut Default::default(),
                &[(1, 0)],
                &Default::default(),
                &Default::default(),
            )?;
            assert_eq!(files.len(), 2);
            doc.tracks[3].clips[0].start = 2000;
        }
        let prior = [1, 2].map(|t| desk.audio(&doc.tracks[t].clips[0]));
        for (split, protect) in [(true, false), (true, true), (false, false)] {
            doc.split_stereo = split;
            doc.tracks[2].clips[0].props.lock.edit = protect;
            desk.studio.refresh(
                doc.clone(),
                desk.studio.path.clone(),
                desk.studio.pool.clone(),
            )?;
            let before = desk.studio.doc.clone();
            desk.studio.tape.mode = live::Mode::Destructive;
            desk.studio.tape.follow_destructive = true;
            desk.studio.span = Some(tools::Span::over(3..=3, &(3000..9000)));
            desk.record()?;
            desk.land();
            let now = desk.studio.doc.as_ref().unwrap();
            let fresh = &desk.clips(3)[0];
            assert_ne!(fresh.media, pair.media);
            assert_eq!(fresh.right.is_some(), split);
            let updated = &now.loose[0];
            let warp = updated.props.warp.as_ref().unwrap();
            assert_eq!(warp.cents, 150);
            assert_eq!(warp.marks, wide.props.warp.as_ref().unwrap().marks);
            assert_eq!(updated.media, fresh.media);
            assert_eq!(updated.right, fresh.right);
            assert_eq!(warp.media, fresh.media);
            assert_eq!(warp.right, fresh.right);
            assert_eq!(warp.cuts.len(), if split { 2 } else { 0 });
            assert_eq!(now.loose[1], locked);
            if split && !protect {
                assert_eq!(warp.cuts[0].media, fresh.media);
                assert_eq!(warp.cuts[1], fresh.right.clone().unwrap());
                for t in [1, 2] {
                    let c = &desk.clips(t)[0];
                    let map = c.props.warp.as_ref().unwrap();
                    assert_eq!(map.cuts, warp.cuts);
                    assert_eq!(map.media, warp.cuts[t - 1].media);
                    assert_eq!(map.sha256, warp.cuts[t - 1].sha256);
                    let old = &doc.tracks[t].clips[0];
                    assert_eq!(
                        (c.start, c.frames, c.offset),
                        (old.start, old.frames, old.offset)
                    );
                    assert_eq!(map.live.is_none(), rendered);
                    if rendered {
                        assert_ne!(c.media, old.media);
                        assert_ne!(c.media, map.media);
                    } else {
                        assert_eq!(c.media, map.media);
                        assert_eq!(c.sha256, map.sha256);
                    }
                }
                if rendered {
                    overwrite::Rendered::check_grouped_peer(
                        before.as_ref().unwrap(),
                        fresh,
                        &desk.studio.path,
                    )?;
                    // Independently render both sources together and compare
                    // each channel with the corresponding replacement.
                    let mut direct = live.clone();
                    for t in [1, 2] {
                        let c = &mut direct.tracks[t].clips[0];
                        let side = &warp.cuts[t - 1];
                        c.props.warp = None;
                        c.media = side.media.clone();
                        c.sha256 = side.sha256.clone();
                    }
                    direct.stretch_live(&tracks, false)?;
                    direct.warp_clips(
                        &desk.studio.path,
                        &mut Default::default(),
                        &[((1, 0), WarpEdit::Tune(150, pair.frames))],
                        &Default::default(),
                        &Default::default(),
                    )?;
                    for t in [1, 2] {
                        assert!(
                            desk.audio(&desk.clips(t)[0]) == desk.audio(&direct.tracks[t].clips[0])
                        );
                    }
                }
            } else {
                for t in [1, 2] {
                    assert_eq!(desk.clips(t)[0], doc.tracks[t].clips[0]);
                }
            }
            let save = desk
                .dir
                .path()
                .join(format!("Shared-{rendered}-{split}-{protect}.brotools"));
            now.save_new(&save)?;
            let reopened = Session::load(&save)?;
            assert_eq!(reopened, *now);
            reopened.audition(&save, &mut Default::default())?;
            desk.studio.run(Action::Undo(false))?;
            assert_eq!(desk.studio.doc, before);
            for t in [1, 2] {
                assert!(desk.audio(&desk.clips(t)[0]) == prior[t - 1]);
            }
            for ((p, _), bytes) in pair.files().zip(&original) {
                assert_eq!(&std::fs::read(desk.dir.path().join(p))?, bytes);
            }
        }
    }
    Ok(())
}

fn follow_recordings() -> Result<()> {
    use brotools_engine::{Elastic, WarpEdit};
    let mut desk = Desk::new()?;
    desk.arm(&[1, 3]);
    desk.record()?;
    desk.step(80);
    desk.studio.run(Action::Stop)?;
    desk.land();
    let mono = desk.clips(1)[0].clone();
    let pair = desk.clips(3)[0].clone();
    assert!(pair.right.is_none());
    let original = desk.audio(&pair);
    let [left, right] = [0, 1].map(|side| {
        let mut c = pair.clone();
        c.props.channel = Some(side);
        c
    });
    let mut doc = desk.studio.doc.clone().unwrap();
    doc.split_stereo = true;
    let mut wide = pair.clone();
    wide.start = mono.start + mono.frames;
    doc.tracks[2].clips = vec![mono.clone(), wide];
    doc.set_elastic(&[2].into(), Some(Elastic::Monophonic))?;
    doc.stretch_live(&[2].into(), true)?;
    let files = doc.warp_clips(
        &desk.studio.path,
        &mut Default::default(),
        &[
            ((2, 0), WarpEdit::Tune(100, mono.frames)),
            ((2, 1), WarpEdit::Tune(100, pair.frames)),
        ],
        &Default::default(),
        &Default::default(),
    )?;
    assert!(files.is_empty());
    let elastic = doc.tracks[2].clips[0].stretched().unwrap();
    doc.loose = vec![pair.clone(), left.clone(), right.clone()];
    desk.studio.refresh(
        doc.clone(),
        desk.studio.path.clone(),
        desk.studio.pool.clone(),
    )?;
    let before = desk.studio.doc.clone();
    desk.studio.tape.mode = live::Mode::Destructive;
    desk.studio.tape.follow_destructive = true;
    desk.studio.span = Some(tools::Span::over(1..=1, &(3000..9000)));
    desk.record()?;
    desk.land();
    let now = desk.studio.doc.as_ref().unwrap();
    let wide = &desk.clips(3)[0];
    let r = wide.right.as_ref().unwrap();
    let converted = &desk.clips(2)[1];
    let map = converted.props.warp.as_ref().unwrap();
    assert_eq!(converted.media, wide.media);
    assert_eq!(converted.right, wide.right);
    assert_eq!(map.cuts[0].media, wide.media);
    assert_eq!(&map.cuts[1], r);
    assert_eq!(now.loose[0].right, wide.right);
    assert_eq!(now.loose[1].media, wide.media);
    assert_eq!(now.loose[2].media, r.media);
    assert_eq!(now.loose[2].sha256, r.sha256);
    assert!(now.loose[..3].iter().all(|c| c.props.channel.is_none()));
    let warp = &desk.clips(2)[0];
    assert_eq!(warp.stretched(), Some(elastic));
    assert_eq!(warp.media, desk.clips(1)[0].media);
    assert_ne!(warp.media, mono.media);
    assert_eq!(warp.props.warp.as_ref().unwrap().media, warp.media);
    assert_eq!(warp.props.warp.as_ref().unwrap().sha256, warp.sha256);
    let save = desk.dir.path().join("Follow.brotools");
    now.save_new(&save)?;
    assert_eq!(Session::load(&save)?, *now);
    desk.studio.run(Action::Undo(false))?;
    assert_eq!(desk.studio.doc, before);
    // Recording over one mono extract must not replace its sibling or parent.
    desk.arm(&[3]);
    doc.tracks[1].clips = vec![right.clone()];
    desk.studio
        .refresh(doc, desk.studio.path.clone(), desk.studio.pool.clone())?;
    desk.studio.span = Some(tools::Span::over(1..=1, &(3000..9000)));
    desk.record()?;
    desk.land();
    let now = desk.studio.doc.as_ref().unwrap();
    assert_eq!(now.loose[0], pair);
    assert_eq!(now.loose[1], left);
    assert_eq!(now.loose[2].media, desk.clips(1)[0].media);
    assert!(now.loose[2].props.channel.is_none());
    assert_eq!(now.loose[2].props.recorded_on, None);
    assert_eq!(desk.clips(1)[0].props.recorded_on, None);
    let sound = desk.audio(&now.loose[2]);
    assert_eq!(sound[1000], original[2001]);
    assert_eq!(desk.audio(&pair), original);
    Ok(())
}
#[test]
fn a_locked_clip_stays_under_the_take() -> Result<()> {
    let mut desk = Desk::new()?;
    desk.arm(&[1]);
    desk.record()?;
    desk.step(60);
    desk.studio.run(Action::Stop)?;
    desk.land();
    let mut doc = desk.studio.doc.clone().unwrap();
    doc.toggle_edit_lock(&BTreeSet::from([(1, 0)]))?;
    let (path, pool) = (desk.studio.path.clone(), desk.studio.pool.clone());
    desk.studio.refresh(doc, path, pool)?;
    let locked = desk.clips(1)[0].clone();
    desk.studio.cursor = 2000;
    desk.record()?;
    desk.step(20);
    desk.studio.run(Action::Stop)?;
    desk.land();
    let [under, over] = desk.clips(1) else {
        panic!()
    };
    assert_eq!(*under, locked);
    assert_eq!((over.start, over.props.layer), (2000, 1));
    Ok(())
}
#[test]
fn both_sides_of_a_split_pair_take_the_same_place() -> Result<()> {
    let mut desk = Desk::new()?;
    split_pair(&mut desk)?;
    desk.arm(&[1]);
    for _ in 0..2 {
        desk.studio.cursor = 1000;
        desk.record()?;
        desk.step(30);
        desk.studio.run(Action::Stop)?;
        desk.land();
        let place = |c: &Clip| (c.start, c.frames, c.props.layer);
        let sides = [1, 2].map(|i| desk.clips(i).iter().map(place).collect::<Vec<_>>());
        assert!(sides[0] == sides[1] && !sides[0].is_empty());
        assert!(sides[0].iter().any(|s| s.0 == 1000));
    }
    Ok(())
}
#[test]
fn the_record_button_arms_and_play_starts() -> Result<()> {
    let mut desk = Desk::new()?;
    let studio = &mut desk.studio;
    studio.press_record()?;
    assert!(studio.tape.ready && studio.tape.live.is_none());
    // Play now asks for a take, which nothing is armed for.
    let refused = studio.run(Action::Play).unwrap_err().to_string();
    assert_eq!(refused, "record-enable a track first");
    // Record stays down for another try.
    assert!(studio.tape.ready && studio.playback.is_none());
    studio.doc.as_mut().unwrap().tracks[1].input = None;
    desk.arm(&[1]);
    let refused = desk.studio.record().unwrap_err().to_string();
    assert_eq!(refused, "choose an input for Kick");
    assert!(!desk.dir.path().join("Audio Files").exists());
    desk.studio.press_record()?;
    desk.studio.run(Action::Stop)?;
    assert!(!desk.studio.tape.ready);
    Ok(())
}
#[test]
fn a_running_take_keeps_the_session_together() -> Result<()> {
    let mut desk = Desk::new()?;
    desk.arm(&[1, 2]);
    desk.record()?;
    desk.step(20);
    let doc = desk.studio.doc.clone();
    for action in [
        Action::Undo(false),
        Action::ClearRange,
        Action::Seek(9),
        Action::Save(false),
    ] {
        assert_eq!(desk.studio.run(action).unwrap_err().to_string(), BUSY);
    }
    assert!(desk.studio.rewire(mix::Wire::Bus(1)).is_err());
    assert!(desk.studio.press_record().is_ok() && desk.studio.doc == doc);
    desk.land();
    assert_eq!(desk.studio.status, "Recorded 2 tracks");
    // Tracks stay armed for the next one.
    assert!(desk.studio.arm.has(1) && desk.studio.arm.has(2));
    Ok(())
}
#[test]
fn automation_in_lanes_is_not_edited_during_a_take() -> Result<()> {
    let mut desk = Desk::new()?;
    use edits::Command;
    use riding::What;
    use special::Special;
    let mut next = desk.studio.doc.clone().unwrap();
    let point = brotools_engine::GainPoint {
        frame: 100,
        gain: 0.5,
        step: false,
    };
    next.tracks[0].gain_points = [point].into();
    desk.studio.put_curves(next)?;
    desk.studio.do_lanes(0, auto_lanes::Do::Only(What::Volume));
    let lane = desk.studio.auto_lanes.id(0, What::Volume);
    let span = tools::Span::over(0..=0, &(0..1_000)).in_lane(lane);
    desk.studio.mark(span.clone())?;
    desk.studio.run(Action::Copy(false))?;
    desk.studio.span = None;
    desk.arm(&[1]);
    desk.record()?;
    desk.step(20);
    desk.studio.span = Some(span);
    let doc = desk.studio.doc.clone();
    for a in [
        Action::Copy(true),
        Action::Delete,
        Action::ClearRange,
        Action::Paste,
        Action::Duplicate,
        Command::Special(Special::Paste { fill: true }).into(),
        Command::Special(Special::ToCurrent).into(),
    ] {
        let why = desk.studio.run(a).unwrap_err();
        assert_eq!(why.to_string(), BUSY);
        assert_eq!(desk.studio.doc, doc);
    }
    desk.studio.press_record()?;
    desk.land();
    Ok(())
}
#[test]
fn a_fader_moves_during_a_take_and_undoes_after_it() -> Result<()> {
    let mut desk = Desk::new()?;
    desk.arm(&[2]);
    desk.record()?;
    desk.step(20);
    let mut next = desk.studio.doc.as_ref().unwrap().tracks[2].clone();
    (next.gain, next.mute) = (0.5, false);
    desk.studio.answer(2, tracks::Ask::Mix(Box::new(next)));
    desk.step(20);
    let after = desk.studio.meters.strips[2].level;
    assert!((after[1][0] / after[0][0] - 0.5).abs() < 0.01);
    desk.studio.run(Action::Play)?;
    desk.land();
    assert_eq!(desk.studio.status, "Recorded 1 track");
    desk.studio.run(Action::Undo(false))?;
    let track = &desk.studio.doc.as_ref().unwrap().tracks[2];
    assert!(track.clips.is_empty() && track.gain == 0.5);
    desk.studio.run(Action::Undo(false))?;
    assert_eq!(desk.studio.doc.as_ref().unwrap().tracks[2].gain, 1.);
    Ok(())
}
/// Whatever is automated, a take leaves the modes alone.
#[test]
fn no_automation_mode_changes_during_a_take() -> Result<()> {
    use brotools_engine::AutomationMode::{Off, Read, Write};
    let mut desk = Desk::new()?;
    desk.arm(&[2]);
    desk.record()?;
    desk.step(20);
    let (doc, steps) = (desk.studio.doc.clone(), desk.studio.history.done());
    for mode in [Write, Off] {
        desk.studio.answer(2, tracks::Ask::Automation(mode));
        assert_eq!(desk.studio.status, format!("Error · {BUSY}"));
        assert!(desk.studio.doc == doc && desk.studio.history.done() == steps);
    }
    desk.studio.run(Action::Play)?;
    desk.land();
    let mode = |desk: &Desk| {
        let doc = desk.studio.doc.as_ref().unwrap();
        doc.tracks[2].props.automation.mode
    };
    assert_eq!(mode(&desk), Read);
    desk.studio.answer(2, tracks::Ask::Automation(Write));
    assert_eq!(mode(&desk), Write);
    Ok(())
}
#[test]
fn a_lost_device_keeps_what_was_recorded() -> Result<()> {
    let mut desk = Desk::new()?;
    desk.arm(&[1, 3]);
    desk.record()?;
    desk.step(50);
    // The driver goes away with both of its callbacks.
    desk.studio.ears.unplug();
    desk.wait();
    let status = &desk.studio.status;
    assert!(
        status.starts_with("Recorded 2 tracks · Kick, Keys: L/R cut short, 00:00:00.")
            && status.ends_with(" kept: the input device stopped"),
        "{status}"
    );
    assert!(desk.clips(1)[0].frames > 5000 && desk.clips(3).len() == 1);
    Ok(())
}
#[test]
fn a_disk_that_cannot_keep_up_is_told_with_tracks_and_length() -> Result<()> {
    // One track, several, and a planned range of twenty seconds.
    for (tracks, names, planned) in [
        (vec![2], "Snare", false),
        (vec![1, 2, 3], "Kick, Snare, Keys: L/R", false),
        (vec![2], "Snare", true),
    ] {
        let mut desk = Desk::new()?;
        desk.arm(&tracks);
        if planned {
            let mut span = tools::Span::new(1, 0);
            span.extend(1, 960_000);
            desk.studio.span = Some(span);
        }
        desk.record()?;
        desk.step(20);
        let live = desk.studio.tape.live.as_ref().unwrap();
        let shared = live.take.as_ref().unwrap().audio().shared();
        shared.hold(true);
        let since = Instant::now();
        while desk.studio.tape.live.is_some() {
            assert!(since.elapsed() < Duration::from_secs(60));
            desk.step(1);
        }
        let count = tracks.len();
        let what = format!(
            "Recorded {count} track{}",
            if count == 1 { "" } else { "s" }
        );
        let frames = desk.clips(tracks[0])[0].frames;
        assert!(tracks.iter().all(|t| desk.clips(*t)[0].frames == frames));
        let kept = clock(frames, RATE);
        let of = if planned { " of 00:00:20.000" } else { "" };
        assert_eq!(
            desk.studio.status,
            format!(
                "{what} · {names} cut short, {kept}{of} kept: the disk was too slow to keep up"
            )
        );
        assert!(frames > 470_000);
    }
    Ok(())
}
#[test]
fn an_input_that_falls_silent_during_a_stop_is_told() -> Result<()> {
    // The output may stop answering as well, so that it never says where.
    for (silent, both) in [(false, false), (true, false), (true, true)] {
        let mut desk = Desk::new()?;
        desk.arm(&[2]);
        desk.record()?;
        desk.step(40);
        // No error, but no block either.
        let intake = match silent {
            true => desk.ends.borrow_mut().1.take(),
            false => None,
        };
        desk.step(40);
        let stage = match both {
            true => desk.ends.borrow_mut().0.take(),
            false => None,
        };
        desk.studio.run(Action::Stop)?;
        desk.land();
        drop((intake, stage));
        let status = &desk.studio.status;
        let kept = clock(desk.clips(2)[0].frames, RATE);
        let told = format!(
            "Recorded 1 track · Snare cut short, {kept} kept: the last of the input never came in"
        );
        assert_eq!(status, if silent { &told } else { "Recorded 1 track" });
    }
    Ok(())
}
#[test]
fn trouble_counts_unless_stop_was_pressed_before() -> Result<()> {
    for (pressed, planned) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut desk = Desk::new()?;
        desk.arm(&[2]);
        if planned {
            let mut span = tools::Span::new(1, 0);
            span.extend(1, 960_000);
            desk.studio.span = Some(span);
        }
        desk.record()?;
        // Everything that was asked for has come in.
        desk.rig.late = [0, 0];
        desk.step(40);
        if pressed {
            desk.studio.run(Action::Stop)?;
        }
        // Half a frame, before playback hears of the stop.
        let ends = desk.ends.clone();
        let half = [0.; 3];
        let now = Instant::now();
        let mut ends = ends.borrow_mut();
        ends.1.as_mut().unwrap().push(&half, now, Duration::ZERO);
        drop(ends);
        // The window is quicker than the next block.
        desk.poll();
        let waits = desk
            .studio
            .tape
            .live
            .as_ref()
            .is_some_and(|l| l.take.is_some());
        assert_eq!(waits, pressed);
        desk.land();
        let kept = clock(desk.clips(2)[0].frames, RATE);
        let of = if planned { " of 00:00:20.000" } else { "" };
        let told = format!(
            "Recorded 1 track · Snare cut short, {kept}{of} kept: the input sent an incomplete block"
        );
        let whole = "Recorded 1 track";
        assert_eq!(desk.studio.status, if pressed { whole } else { &told });
    }
    Ok(())
}
#[test]
fn an_input_lost_right_before_stop_is_told() -> Result<()> {
    let mut desk = Desk::new()?;
    desk.arm(&[2]);
    desk.record()?;
    desk.rig.late = [0, 0];
    desk.step(40);
    desk.studio.ears.unplug();
    // Before the window has looked again.
    desk.studio.run(Action::Stop)?;
    desk.land();
    let status = &desk.studio.status;
    assert!(
        status.starts_with("Recorded 1 track · Snare cut short, ")
            && status.ends_with(" kept: the input device stopped"),
        "{status}"
    );
    Ok(())
}
#[test]
fn playback_that_falls_silent_is_not_blamed_on_the_input() -> Result<()> {
    for (planned, looped) in [(false, false), (true, false), (true, true)] {
        let mut desk = Desk::new()?;
        desk.arm(&[2]);
        if looped {
            desk.studio.tape.mode = Mode::Loop;
        }
        if planned {
            let mut span = tools::Span::new(1, 0);
            span.extend(1, 960_000);
            desk.studio.span = Some(span);
        }
        desk.record()?;
        desk.step(40);
        // Only the input goes on.
        let stage = desk.ends.borrow_mut().0.take();
        desk.step(40);
        desk.studio.run(Action::Stop)?;
        desk.land();
        drop(stage);
        let status = &desk.studio.status;
        assert!(
            status.starts_with("Recorded 1 track · Snare cut short"),
            "{status}"
        );
        assert!(
            status.ends_with("kept: playback stopped before its end"),
            "{status}"
        );
    }
    Ok(())
}
#[test]
fn takes_that_go_to_recovery_are_told_as_fully() -> Result<()> {
    let mut desk = Desk::new()?;
    split_pair(&mut desk)?;
    desk.arm(&[1]);
    desk.record()?;
    let name = desk.studio.doc.as_ref().unwrap().tracks[1].name.clone();
    // The first side has no file at all.
    let mut takes = finished(&mut desk);
    takes.retain(|t| t.track == 2);
    let [take] = &mut takes[..] else { panic!() };
    (take.partial, take.cause, take.kept) = (true, "the playback device failed".into(), 24_000);
    take.notices = "1 device change(s)".into();
    let takes = takes.into_iter().map(|t| (t, Err("unreadable".into())));
    let told = desk
        .studio
        .place_live((takes.collect(), vec![]), None, None)
        .unwrap_err();
    let wanted = format!(
        "Recorded 0 tracks · {name} cut short, 00:00:00.500 kept: the playback device failed · 1 device change(s) · "
    );
    assert!(told.starts_with(&wanted), "{told}");
    Ok(())
}
#[test]
fn a_split_pair_cut_short_is_named_once() -> Result<()> {
    let mut desk = Desk::new()?;
    split_pair(&mut desk)?;
    desk.arm(&[1]);
    desk.record()?;
    desk.step(20);
    desk.studio.ears.unplug();
    desk.wait();
    let name = desk.studio.doc.as_ref().unwrap().tracks[1].name.clone();
    let status = &desk.studio.status;
    let told = format!("Recorded 2 tracks · {name} cut short, 00:00:00.");
    assert!(status.starts_with(&told), "{status}");
    Ok(())
}
#[test]
fn a_track_name_makes_a_file_name() {
    assert_eq!(
        [plain(" a/b: "), plain(".."), plain("")],
        ["a_b_", "Audio", "Audio"]
    );
}
/// Ends the running take by hand, before the session takes it in.
fn finished(desk: &mut Desk) -> Vec<TrackTake> {
    desk.step(20);
    let mut live = desk.studio.tape.live.take().unwrap();
    live.stop();
    let keylive::Reel::Audio(take) = live.take.take().unwrap() else {
        panic!("a take without audio");
    };
    let done = take.finish();
    assert!(done.errors.is_empty());
    done.takes
}
fn split_pair(desk: &mut Desk) -> Result<()> {
    let mut doc = desk.studio.doc.clone().unwrap();
    for (i, side) in [(1, 1), (2, 2)] {
        let take = serde_json::json!({"group": 1, "lane": 0, "side": side});
        doc.tracks[i].take = Some(serde_json::from_value(take)?);
    }
    let (path, pool) = (desk.studio.path.clone(), desk.studio.pool.clone());
    desk.studio.refresh(doc, path, pool)
}
#[test]
fn half_of_a_pair_clears_nothing_and_can_be_recovered() -> Result<()> {
    let mut desk = Desk::new()?;
    split_pair(&mut desk)?;
    desk.arm(&[1, 3]);
    for _ in 0..2 {
        desk.studio.cursor = 0;
        desk.record()?;
        desk.step(60);
        desk.studio.run(Action::Stop)?;
        desk.land();
    }
    let old = [1, 2].map(|i| desk.clips(i).to_vec());
    desk.studio.cursor = 1000;
    desk.record()?;
    let project = desk.studio.path.clone();
    let takes = finished(&mut desk).into_iter().map(|take| {
        let made = match take.track {
            2 => Err("unreadable".into()),
            _ => clips(&take, &project).map_err(|e| e.to_string()),
        };
        (take, made)
    });
    let written = (takes.collect(), vec![]);
    let told = desk.studio.place_live(written, None, None).unwrap_err();
    assert!(
        told.starts_with("Recorded 1 track · ") && told.contains("unreadable"),
        "{told}"
    );
    assert_eq!([1, 2].map(|i| desk.clips(i).to_vec()), old);
    // The independent track has its take, and both sides can be opened.
    assert!(desk.clips(3).iter().any(|c| c.start == 1000));
    for name in ["Kick_03", "Snare_03"] {
        let file = format!("Audio Files/{name}.wav.recovery.brotools");
        let saved = Session::load(&desk.dir.path().join(file))?;
        assert_eq!(saved.tracks[0].clips[0].start, 1000);
    }
    Ok(())
}
#[test]
fn a_take_with_no_layer_left_is_recovered() -> Result<()> {
    let mut desk = Desk::new()?;
    desk.arm(&[1]);
    desk.record()?;
    desk.step(60);
    desk.studio.run(Action::Stop)?;
    desk.land();
    let mut doc = desk.studio.doc.clone().unwrap();
    doc.tracks[1].clips[0].props.layer = i32::MAX;
    doc.toggle_edit_lock(&BTreeSet::from([(1, 0)]))?;
    let (path, pool) = (desk.studio.path.clone(), desk.studio.pool.clone());
    desk.studio.refresh(doc, path, pool)?;
    let before = desk.studio.doc.clone();
    desk.studio.cursor = 0;
    desk.record()?;
    desk.step(20);
    desk.studio.run(Action::Stop)?;
    desk.land();
    assert_eq!(desk.studio.doc, before);
    assert!(desk.studio.status.contains("Kick_02.wav.recovery.brotools"));
    Ok(())
}
#[test]
fn an_editor_opened_during_a_take_cannot_undo_it() -> Result<()> {
    let mut desk = Desk::new()?;
    desk.studio.open_routes(routes::Page::Bus);
    desk.arm(&[1]);
    assert!(desk.record().is_err() && desk.studio.tape.live.is_none());
    desk.studio.routes = None;
    desk.record()?;
    desk.step(20);
    desk.studio.run(Action::Stop)?;
    desk.studio.open_routes(routes::Page::Bus);
    // Even if the take lands in the very next frame.
    let since = Instant::now();
    while desk.studio.tape.live.is_some() {
        assert!(since.elapsed() < Duration::from_secs(20));
        desk.step(1);
        assert!(desk.studio.routes.is_none());
        desk.studio.open_routes(routes::Page::Bus);
        thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(desk.clips(1).len(), 1);
    Ok(())
}
#[test]
fn the_strip_of_an_armed_track_is_silent_in_the_backing() -> Result<()> {
    let mut desk = Desk::new()?;
    let tone = brotools_engine::plugins::Insert::new("signal");
    let mut doc = desk.studio.doc.clone().unwrap();
    doc.tracks[0].mute = true;
    doc.tracks[1].mute = false;
    doc.tracks[1].inserts.push(tone);
    let (path, pool) = (desk.studio.path.clone(), desk.studio.pool.clone());
    desk.studio.refresh(doc, path, pool)?;
    desk.arm(&[1]);
    // The generator is heard by itself, so the cable would carry it back.
    let mut player = desk.studio.player(&desk.studio.doc.clone().unwrap())?;
    player.play();
    let mut out = [[0.; 2]; 4096];
    player.render(&mut out);
    assert!(out.iter().any(|f| f[0] != 0.));
    // The live strip has it instead, so here it may not sound as well.
    let rest = super::backing(desk.studio.doc.as_ref().unwrap(), &BTreeSet::from([1]))?;
    let mut player = desk.studio.player(&rest)?;
    player.play();
    player.render(&mut out);
    assert!(out.iter().all(|f| *f == [0.; 2]));
    desk.record()?;
    desk.step(40);
    assert!(desk.studio.meters.strips[1].level[1][0] > 0.05);
    desk.studio.run(Action::Stop)?;
    desk.land();
    assert_eq!(desk.studio.doc.as_ref().unwrap().tracks[1].inserts.len(), 1);
    Ok(())
}
#[test]
fn the_controls_of_a_running_take_hold_still() -> Result<()> {
    let mut desk = Desk::new()?;
    desk.arm(&[1]);
    desk.record()?;
    desk.step(5);
    let doc = desk.studio.doc.clone();
    for how in [
        arm::Press::Record(arm::Reach::One),
        arm::Press::Safe(arm::Reach::One),
    ] {
        desk.studio.status.clear();
        desk.studio.arm(1, how);
        assert!(desk.studio.arm.has(1) && desk.studio.status.ends_with(BUSY));
    }
    desk.studio.choose_source(1, arm::Choice::Input(None));
    assert_eq!(desk.studio.doc, doc);
    // A render would have nothing to put its result into.
    desk.studio.press_render(0, freeze::Press::Toggle);
    assert!(!desk.studio.rendering() && desk.studio.status.starts_with("Error"));
    desk.studio.run(Action::Stop)?;
    desk.land();
    desk.studio.choose_source(1, arm::Choice::Input(None));
    assert!(desk.studio.doc.as_ref().unwrap().tracks[1].input.is_none());
    Ok(())
}
#[test]
fn a_dialog_does_not_take_the_keys_that_stop() -> Result<()> {
    use egui::{Key, Modifiers};
    for (key, modifiers) in [
        (Key::Space, Modifiers::NONE),
        (Key::Space, Modifiers::COMMAND),
        (Key::F12, Modifiers::NONE),
    ] {
        let mut desk = Desk::new()?;
        desk.arm(&[1]);
        desk.record()?;
        desk.step(5);
        desk.studio.setup_open = true;
        let event = egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        };
        let input = egui::RawInput {
            events: vec![event],
            modifiers,
            ..Default::default()
        };
        let _ = desk.ctx.run(input, |ctx| desk.studio.stop_keys(ctx));
        assert!(desk.studio.tape.live.as_ref().unwrap().stopping.is_some());
        desk.land();
    }
    Ok(())
}
#[test]
fn a_track_in_input_only_is_heard_during_a_take_without_being_recorded() -> Result<()> {
    let mut desk = Desk::new()?;
    desk.arm(&[1]);
    desk.record()?;
    desk.step(20);
    assert_eq!(desk.studio.meters.strips[2].level, [[0.; 2]; 2]);
    desk.studio.arm(2, arm::Press::Input(arm::Reach::One));
    desk.step(20);
    // Its strip is muted, and the input still shows.
    let level = desk.studio.meters.strips[2].level;
    assert!(level[0][0] > 0. && level[1] == [0.; 2]);
    desk.studio.run(Action::Stop)?;
    desk.land();
    assert_eq!(desk.studio.status, "Recorded 1 track");
    assert!(desk.clips(2).is_empty());
    Ok(())
}
/// Loops over the range for this many blocks, then stops.
fn looped(desk: &mut Desk, range: Range<u64>, blocks: usize) -> Result<()> {
    let mut span = tools::Span::new(1, range.start);
    span.extend(1, range.end);
    desk.studio.span = Some(span);
    desk.studio.tape.mode = Mode::Loop;
    desk.record()?;
    desk.step(blocks);
    desk.studio.run(Action::Stop)?;
    desk.land();
    Ok(())
}
#[test]
fn guitar_capture_uses_one_snapshot_for_every_pass() -> Result<()> {
    let mut desk = Desk::new()?;
    desk.arm(&[1]);
    desk.studio.tape.guitar_next = true;
    assert!(desk.record().is_err());
    assert!(desk.studio.tape.live.is_none() && desk.studio.tape.guitar_next);
    desk.studio.arrange("Set up guitar", |doc| {
        let mut amp = Insert::new("amp");
        amp.params.insert("voice".into(), 2.);
        doc.tracks[1].inserts = vec![Insert::new("drive"), amp];
        Ok(())
    })?;
    looped(&mut desk, 0..48000, 520)?;
    assert!(!desk.studio.tape.guitar_next);
    let doc: Session =
        serde_json::from_slice(&serde_json::to_vec(desk.studio.doc.as_ref().unwrap())?)?;
    assert_eq!(doc.tracks.len(), 6, "{}", desk.studio.status);
    for i in [1, 4, 5] {
        let props = &doc.tracks[i].clips[0].props;
        assert_eq!(props.amp.as_ref().unwrap()["voice"], 2.);
        assert_eq!(props.pedals[0].plugin, "drive");
    }
    assert!(doc.tracks[0].clips[0].props.amp.is_none());
    Ok(())
}
#[test]
fn loop_takes_leave_the_latest_on_the_track_and_the_rest_beside_it() -> Result<()> {
    let mut desk = Desk::new()?;
    desk.arm(&[1, 3]);
    let before = desk.studio.doc.clone();
    // Two whole passes of 188 blocks, and most of a third.
    looped(&mut desk, 0..48000, 520)?;
    assert_eq!(desk.studio.status, "Recorded 2 tracks");
    let doc = desk.studio.doc.clone().unwrap();
    let names = doc.tracks.iter().map(|t| t.name.as_str());
    let added = [
        "Kick · Take 1",
        "Keys: L/R · Take 1",
        "Kick · Take 2",
        "Keys: L/R · Take 2",
    ];
    assert!(names.skip(4).eq(added));
    for (own, others) in [(1, [4, 6]), (3, [5, 7])] {
        let main = doc.tracks[own].take.unwrap();
        let id = doc.tracks[own].props.recording_id.unwrap();
        assert_eq!(doc.tracks[own].clips[0].props.recorded_on, Some(id));
        assert!(
            others
                .iter()
                .all(|&t| doc.tracks[t].clips[0].props.recorded_on == Some(id))
        );
        assert_eq!(main.lane, 0);
        for (n, i) in others.into_iter().enumerate() {
            let track = &doc.tracks[i];
            let take = track.take.unwrap();
            assert_eq!((take.group, take.lane), (main.group, n as u32 + 1));
            assert!(track.mute && track.clips.len() == 1);
            assert_eq!((track.clips[0].start, track.clips[0].frames), (0, 48000));
        }
        let last = &desk.clips(own)[0];
        assert!(desk.clips(own).len() == 1 && last.start == 0);
        assert!((24000..48000).contains(&last.frames));
        // All of them share one recording.
        assert!(
            others
                .iter()
                .all(|&i| doc.tracks[i].clips[0].media == last.media)
        );
    }
    assert_ne!(
        doc.tracks[1].props.recording_id,
        doc.tracks[3].props.recording_id
    );
    let saved = desk.dir.path().join("Loops.brotools");
    doc.save_new(&saved)?;
    let restored = Session::load(&saved)?;
    let rules = brotools_engine::MatchCriteria {
        recorded: true,
        time: brotools_engine::MatchTime::Any,
        ..Default::default()
    };
    assert_eq!(restored.matching_alternates((1, 0), rules)?.len(), 2);
    // Every pass heard the same music through the cable.
    for i in [4, 6, 1] {
        let taken = desk.audio(&desk.clips(i)[0]);
        let same = taken
            .iter()
            .zip(&desk.music)
            .skip(500)
            .all(|(a, b)| *a == b[0]);
        assert!(same, "track {i}");
    }
    desk.studio.run(Action::Undo(false))?;
    assert_eq!(desk.studio.doc, before);
    Ok(())
}
#[test]
fn loop_takes_leave_the_lights_of_tracks_with_one_name() -> Result<()> {
    let mut desk = Desk::new()?;
    desk.studio.doc.as_mut().unwrap().tracks[2].name = "Kick".into();
    desk.arm(&[1]);
    desk.studio.arm(2, arm::Press::Safe(arm::Reach::One));
    desk.studio.arm(3, arm::Press::Input(arm::Reach::One));
    let lights = |desk: &Desk| {
        let arm = &desk.studio.arm;
        (arm.has(1), arm.lamp(2, None).safe, arm.only().contains(&3))
    };
    assert_eq!(lights(&desk), (true, true, true));
    looped(&mut desk, 0..48000, 520)?;
    assert_eq!(desk.studio.doc.as_ref().unwrap().tracks.len(), 6);
    assert_eq!(lights(&desk), (true, true, true));
    desk.studio.run(Action::Undo(false))?;
    assert_eq!(lights(&desk), (true, true, true));
    desk.studio.run(Action::Undo(true))?;
    assert_eq!(lights(&desk), (true, true, true));
    Ok(())
}
#[test]
fn takes_in_a_folder_leave_the_lights_where_they_are() -> Result<()> {
    let mut desk = Desk::new()?;
    let mut doc = desk.studio.doc.clone().unwrap();
    let folder = doc.add_folder("Drums", 0, false)?;
    doc.tracks[2].props.within = doc.tracks[folder].props.folder.map(|f| f.id);
    for i in [2, 3] {
        doc.tracks[i].name = "Kick".into();
    }
    // Folder, the Kick in it, music, the other Kick, Keys.
    doc.move_tracks(&[1].into(), 3, None)?;
    let (path, pool) = (desk.studio.path.clone(), desk.studio.pool.clone());
    desk.studio.refresh(doc, path, pool)?;
    let find = |desk: &Desk| {
        let doc = desk.studio.doc.as_ref().unwrap();
        let named = |n: &str| {
            let all = doc.tracks.iter().enumerate();
            let all = all.filter(|(_, t)| t.name == n);
            all.map(|(i, _)| i).collect::<Vec<_>>()
        };
        [named("Kick"), named("Keys: L/R")].concat()
    };
    let [inside, other, keys] = find(&desk)[..] else {
        panic!("{:?}", find(&desk))
    };
    desk.arm(&[inside]);
    desk.studio.arm(other, arm::Press::Safe(arm::Reach::One));
    desk.studio.arm(keys, arm::Press::Input(arm::Reach::One));
    looped(&mut desk, 0..48000, 520)?;
    assert_eq!(desk.studio.status, "Recorded 1 track");
    let lit = |desk: &Desk| {
        let [a, b, c] = find(desk)[..] else { panic!() };
        let arm = &desk.studio.arm;
        assert!(arm.has(a) && arm.lamp(b, None).safe && arm.only().contains(&c));
        [a, b, c]
    };
    // Two lanes came between them.
    assert_eq!(lit(&desk), [inside, other + 2, keys + 2]);
    desk.studio.run(Action::Undo(false))?;
    assert_eq!(lit(&desk), [inside, other, keys]);
    desk.studio.run(Action::Undo(true))?;
    assert_eq!(lit(&desk), [inside, other + 2, keys + 2]);
    Ok(())
}
#[test]
fn a_take_counts_as_playback_for_scrolling() -> Result<()> {
    let mut desk = Desk::new()?;
    desk.arm(&[1]);
    desk.record()?;
    // Over before the window was drawn.
    desk.studio.scrolling.mode = scrolling::Mode::After;
    desk.studio.scrolling.watch(false);
    let view = scrolling::View {
        zoom: 10.,
        scroll: 0.,
        visible: 1000.,
        hidden: 9000.,
        cursor: 5000,
        chosen: Default::default(),
    };
    assert_eq!(desk.studio.scrolling.follow(&view), 0.5);
    Ok(())
}
#[test]
fn a_pass_that_ends_before_its_middle_is_a_take() -> Result<()> {
    let mut desk = Desk::new()?;
    split_pair(&mut desk)?;
    desk.arm(&[1]);
    // The loop reaches past the last clip of the session.
    looped(&mut desk, 40000..90000, 440)?;
    assert_eq!(desk.studio.status, "Recorded 2 tracks");
    let doc = desk.studio.doc.as_ref().unwrap();
    // Both sides have two alternates more, and the second pass.
    assert_eq!(doc.tracks.len(), 8);
    let take = |i: usize| doc.tracks[i].take.map(|t| (t.group, t.lane, t.side));
    let takes = [(1, 1, 1), (1, 1, 2), (1, 2, 1), (1, 2, 2)];
    assert_eq!([4, 5, 6, 7].map(take), takes.map(Some));
    for i in [1, 2, 4, 5] {
        let [clip] = desk.clips(i) else { panic!() };
        assert_eq!((clip.start, clip.frames), (40000, 50000));
    }
    // The third goes on where the second ends in the recording.
    for (i, main) in [(6, 1), (7, 2)] {
        let ([clip], [last]) = (desk.clips(i), desk.clips(main)) else {
            panic!()
        };
        assert!(clip.start == 40000 && (1..25000).contains(&clip.frames));
        assert_eq!(clip.offset, last.offset + 50000);
    }
    // The only pass stays, however short.
    let mut desk = Desk::new()?;
    desk.arm(&[1]);
    looped(&mut desk, 0..48000, 40)?;
    assert_eq!(
        (
            desk.clips(1).len(),
            desk.studio.doc.as_ref().unwrap().tracks.len()
        ),
        (1, 4)
    );
    Ok(())
}
#[test]
fn a_loop_needs_a_second() -> Result<()> {
    let mut desk = Desk::new()?;
    desk.arm(&[1]);
    desk.studio.tape.mode = Mode::Loop;
    assert!(desk.record().is_err());
    let mut span = tools::Span::new(1, 0);
    span.extend(1, 47999);
    desk.studio.span = Some(span);
    assert!(desk.record().is_err() && desk.studio.tape.live.is_none());
    assert!(!desk.dir.path().join("Audio Files").exists());
    Ok(())
}
#[test]
fn a_cancelled_take_leaves_nothing_behind() -> Result<()> {
    for mode in [Mode::Normal, Mode::Loop] {
        let mut desk = Desk::new()?;
        desk.arm(&[1, 3]);
        desk.studio.cursor = 700;
        let other = desk.dir.path().join("Audio Files/Kick_01.wav");
        std::fs::create_dir_all(other.parent().unwrap())?;
        std::fs::write(&other, "someone else's")?;
        if mode == Mode::Loop {
            let mut span = tools::Span::new(1, 700);
            span.extend(1, 48700);
            desk.studio.span = Some(span);
        }
        desk.studio.tape.mode = mode;
        let before = desk.studio.doc.clone();
        desk.record()?;
        desk.step(250);
        desk.studio.run(Action::Cancel)?;
        desk.land();
        assert_eq!(desk.studio.status, "Recording canceled");
        assert_eq!((&desk.studio.doc, desk.studio.cursor), (&before, 700));
        let files = std::fs::read_dir(other.parent().unwrap())?;
        assert_eq!(files.count(), 1);
        assert_eq!(std::fs::read_to_string(&other)?, "someone else's");
        // There is nothing to cancel once it is over.
        desk.studio.run(Action::Cancel)?;
        assert_eq!(desk.studio.doc, before);
    }
    Ok(())
}
#[test]
fn a_take_never_gets_a_name_that_undo_still_needs() -> Result<()> {
    let mut desk = Desk::new()?;
    desk.arm(&[1]);
    let take = |desk: &mut Desk| -> Result<()> {
        desk.studio.cursor = 0;
        desk.record()?;
        desk.step(30);
        desk.studio.run(Action::Stop)?;
        desk.land();
        Ok(())
    };
    take(&mut desk)?;
    desk.studio.run(Action::Undo(false))?;
    // Redo still wants the file, which is away for the moment.
    let first = desk.dir.path().join("Audio Files/Kick_01.wav");
    let away = desk.dir.path().join("away.wav");
    std::fs::rename(&first, &away)?;
    take(&mut desk)?;
    assert!(desk.clips(1)[0].media.ends_with("Kick_02.wav") && !first.exists());
    Ok(())
}
#[test]
fn a_take_holds_the_session_and_the_window() -> Result<()> {
    let mut desk = Desk::new()?;
    desk.arm(&[1]);
    assert!(!desk.studio.taken());
    desk.record()?;
    desk.step(5);
    assert!(desk.studio.taken() && !desk.studio.asked());
    let mut input = egui::RawInput::default();
    let root = input.viewports.entry(egui::ViewportId::ROOT).or_default();
    root.events.push(egui::ViewportEvent::Close);
    let studio = &mut desk.studio;
    let out = desk.ctx.run(input, |ctx| studio.closing(ctx));
    let commands = &out.viewport_output[&egui::ViewportId::ROOT].commands;
    assert!(commands.contains(&egui::ViewportCommand::CancelClose));
    desk.land();
    assert_eq!(desk.clips(1).len(), 1);
    Ok(())
}
#[test]
fn a_recording_through_a_treated_strip_stays_dry() -> Result<()> {
    let mut desk = Desk::new()?;
    let inserts = vec![brotools_engine::plugins::Insert::new("hall")];
    let doc = desk.studio.doc.as_mut().unwrap();
    (doc.tracks[2].mute, doc.tracks[2].inserts) = (false, inserts);
    desk.arm(&[2]);
    desk.step(20);
    desk.record()?;
    desk.step(80);
    desk.studio.run(Action::Stop)?;
    desk.land();
    let clip = desk.clips(2)[0].clone();
    let taken = desk.audio(&clip);
    let dry = (0..RATE as usize).any(|from| {
        let mut all = taken.iter().zip(from..);
        all.all(|(x, n)| *x == signal(3, n))
    });
    assert!(taken.len() > 9000 && dry);
    Ok(())
}
#[test]
fn a_sleeping_take_lane_cannot_wake_during_a_take() -> Result<()> {
    let mut desk = Desk::new()?;
    let doc = desk.studio.doc.as_mut().unwrap();
    let mut lane = doc.tracks[0].clone();
    lane.name = "Old take".into();
    lane.mute = true;
    lane.inserts = vec![brotools_engine::plugins::Insert::new("eq7")];
    let at = |left| Pan {
        left,
        right: None,
        center: 0.,
    };
    (lane.pan, lane.balance) = (Some(at(0.)), 0.);
    let moved = at(-0.5);
    let take = |lane| {
        let (group, side) = (1, 0);
        Some(brotools_engine::Take { group, lane, side })
    };
    (doc.tracks[0].take, lane.take) = (take(0), take(1));
    doc.tracks.push(lane);
    desk.arm(&[2]);
    desk.record()?;
    desk.step(10);
    // Moved first, in the same gesture. That can stay.
    let mut next = desk.studio.doc.as_ref().unwrap().tracks[4].clone();
    next.pan = Some(moved);
    desk.studio
        .answer(4, tracks::Ask::Mix(Box::new(next.clone())));
    next.mute = false;
    desk.studio.answer(4, tracks::Ask::Mix(Box::new(next)));
    let pan = |desk: &Desk| desk.studio.doc.as_ref().unwrap().tracks[4].pan;
    assert_eq!(pan(&desk), Some(moved));
    let muted = |desk: &Desk| {
        let doc = desk.studio.doc.as_ref().unwrap();
        doc.tracks.iter().map(|t| t.mute).collect::<Vec<_>>()
    };
    assert!(muted(&desk)[4]);
    let told = "Error · Old take can only be heard after the recording";
    assert_eq!(desk.studio.status, told);
    // All that can be heard is.
    desk.studio.answer(0, tracks::Ask::MuteAll(false));
    assert_eq!(muted(&desk), [false, false, false, false, true]);
    assert!(desk.studio.tape.live.is_some() && desk.studio.playback.is_some());
    desk.studio.run(Action::Stop)?;
    desk.land();
    Ok(())
}
#[test]
fn a_refused_take_lane_leaves_the_chosen_one_during_a_take() -> Result<()> {
    let mut desk = Desk::new()?;
    let doc = desk.studio.doc.as_mut().unwrap();
    let take = |lane| {
        let (group, side) = (1, 0);
        Some(brotools_engine::Take { group, lane, side })
    };
    doc.tracks[0].take = take(0);
    let mut lane = doc.tracks[0].clone();
    (lane.name, lane.take) = ("Old take".into(), take(1));
    doc.tracks.push(lane);
    doc.tracks[0].inserts = vec![brotools_engine::plugins::Insert::new("eq7")];
    doc.select_take(4)?;
    doc.set_mute(4, true)?;
    let before = doc.clone();
    assert!(!before.chosen()[0] && before.chosen()[4]);
    desk.arm(&[2]);
    desk.record()?;
    desk.step(10);
    let mut next = before.tracks[0].clone();
    next.mute = false;
    desk.studio.answer(0, tracks::Ask::Mix(Box::new(next)));
    assert!(desk.studio.status.contains("after the recording"));
    let now = desk.studio.doc.as_ref().unwrap();
    assert_eq!(now.chosen(), before.chosen());
    assert!(now.tracks[0].mute && now.tracks[4].mute);
    desk.studio.run(Action::Stop)?;
    desk.land();
    Ok(())
}
#[test]
fn a_folder_opens_its_chosen_take_lane_during_a_take() -> Result<()> {
    let mut desk = Desk::new()?;
    let doc = desk.studio.doc.as_mut().unwrap();
    let take = |lane| {
        let (group, side) = (1, 0);
        Some(brotools_engine::Take { group, lane, side })
    };
    doc.tracks[0].take = take(0);
    let mut lane = doc.tracks[0].clone();
    lane.name = "Old take".into();
    lane.inserts = vec![brotools_engine::plugins::Insert::new("eq7")];
    lane.take = take(1);
    doc.tracks.push(lane);
    let folder = doc.add_folder("Folder", 5, false)?;
    doc.tracks[folder].mute = true;
    let id = doc.tracks[folder].props.folder.map(|f| f.id);
    doc.tracks[4].props.within = id;
    desk.arm(&[2]);
    desk.record()?;
    desk.step(10);
    let mut next = desk.studio.doc.as_ref().unwrap().tracks[folder].clone();
    next.mute = false;
    desk.studio.answer(folder, tracks::Ask::Mix(Box::new(next)));
    let doc = desk.studio.doc.as_ref().unwrap();
    // The lane was only muted, so it is ready to be heard.
    assert!(!doc.tracks[folder].mute && !doc.tracks[4].mute);
    assert!(
        !desk.studio.status.starts_with("Error"),
        "{}",
        desk.studio.status
    );
    desk.studio.run(Action::Stop)?;
    desk.land();
    Ok(())
}
#[test]
fn an_armed_track_stays_silent_after_the_selection_too() -> Result<()> {
    let mut desk = Desk::new()?;
    // The backing has audio well beyond the selection.
    let mut doc = desk.studio.doc.clone().unwrap();
    doc.tracks[0].input = Some(Input {
        first: 3,
        stereo: false,
    });
    let rest = super::backing(&doc, &BTreeSet::from([0]))?;
    let mut player = desk.studio.player(&rest)?;
    player.play();
    let mut out = vec![[0.; 2]; RATE as usize];
    player.render(&mut out);
    assert!(out.iter().all(|f| *f == [0.; 2]));
    Ok(())
}

/// Punches in and out by the Record button, and returns the two places.
fn punch(desk: &mut Desk, blocks: usize) -> Result<Range<u64>> {
    desk.studio.press_record()?;
    let from = desk.studio.tape.live.as_ref().unwrap().at;
    desk.step(blocks);
    desk.studio.press_record()?;
    Ok(from..desk.studio.tape.live.as_ref().unwrap().at)
}
fn quick(desk: &mut Desk) -> Result<()> {
    desk.studio.tape.mode = Mode::Quick;
    desk.rig = Rig::new(4, RATE, 256);
    desk.studio.run(Action::Play)
}
#[test]
fn punches_are_cut_from_one_background_recording() -> Result<()> {
    let mut desk = Desk::new()?;
    // The track has a recording already, which the punches go into.
    desk.arm(&[1]);
    desk.record()?;
    desk.step(140);
    desk.studio.run(Action::Stop)?;
    desk.land();
    let old = desk.clips(1)[0].clone();
    assert!(old.frames > 30000);
    let steps = desk.studio.history.done();
    desk.studio.cursor = 0;
    quick(&mut desk)?;
    desk.step(20);
    let live = desk.studio.tape.live.as_ref().unwrap();
    assert!(!live.records_now() && !desk.studio.replaced(1));
    assert!(!desk.studio.ears.hears(1));
    let first = punch(&mut desk, 20)?;
    desk.step(20);
    desk.studio.press_record()?;
    desk.step(1);
    // While punched, the input is heard and the recording is not.
    assert!(desk.studio.ears.hears(1) && desk.studio.replaced(1));
    desk.step(15);
    desk.studio.press_record()?;
    desk.step(1);
    assert!(!desk.studio.ears.hears(1));
    desk.step(10);
    desk.studio.run(Action::Stop)?;
    desk.land();
    assert_eq!(desk.studio.status, "Recorded 1 track");
    let mut clips = desk.clips(1).to_vec();
    clips.sort_by_key(|c| c.start);
    assert_eq!(clips.len(), 5);
    assert!(old.props.recorded_on.is_some());
    assert!(
        clips
            .iter()
            .all(|c| c.props.recorded_on == old.props.recorded_on)
    );
    let names = clips.iter().map(clip_list::title).collect::<Vec<_>>();
    assert_eq!(
        names,
        ["Kick_01", "Kick_02-01", "Kick_01", "Kick_02-02", "Kick_01"]
    );
    let fade = u64::from(RATE) / 100;
    let new = &clips[1];
    // The fades lie outside of the punch itself.
    assert_eq!(new.start + fade, first.start);
    assert_eq!(new.start + new.frames, first.end + fade);
    assert_eq!(clips[0].start + clips[0].frames, first.start);
    assert_eq!(clips[2].start, first.end);
    let fades = new.fades.unwrap();
    assert_eq!((fades.fade_in, fades.fade_out), (fade, fade));
    // In time with the session, as the cable carries it.
    let taken = desk.audio(new);
    let music = &desk.music[new.start as usize..];
    let off = taken.iter().zip(music).filter(|(a, b)| **a != b[0]);
    assert!(off.count() < 3);
    // Both come from one file that holds more on either side.
    assert_eq!(new.media, clips[3].media);
    let wav = hound::WavReader::open(desk.dir.path().join(&new.media))?;
    assert!(new.offset > 4000 && u64::from(wav.duration()) > clips[3].offset + clips[3].frames);
    // One step takes back all of it.
    assert_eq!(desk.studio.history.done(), steps + 1);
    desk.studio.run(Action::Undo(false))?;
    assert_eq!(desk.clips(1), [old]);
    Ok(())
}
#[test]
fn a_punch_is_cut_from_the_files_of_both_sides() -> Result<()> {
    let mut desk = Desk::new()?;
    desk.studio
        .run(Action::Command(edits::Command::Interleaved(false)))?;
    desk.arm(&[3]);
    quick(&mut desk)?;
    desk.step(20);
    let punched = punch(&mut desk, 20)?;
    desk.step(10);
    desk.studio.run(Action::Stop)?;
    desk.land();
    let clips = desk.clips(3);
    assert_eq!(clips.len(), 1);
    let keys = clips[0].clone();
    assert_eq!(keys.start..keys.start + keys.frames, punched);
    assert_eq!(clip_list::title(&keys), "Keys_ L_R_01-01");
    let right = keys.right.clone().unwrap();
    assert!(keys.media.ends_with("Keys_ L_R_01.L.wav"));
    assert!(right.media.ends_with("Keys_ L_R_01.R.wav"));
    let other = Clip {
        media: right.media,
        ..keys.clone()
    };
    for (clip, c) in [(&keys, 2), (&other, 3)] {
        let wanted = (0..clip.frames).map(|n| signal(c, (clip.offset + n) as usize));
        assert!(desk.audio(clip).into_iter().eq(wanted));
    }
    Ok(())
}
#[test]
fn a_pass_without_a_punch_leaves_nothing() -> Result<()> {
    let mut desk = Desk::new()?;
    desk.arm(&[1]);
    let (before, steps) = (desk.studio.doc.clone(), desk.studio.history.done());
    quick(&mut desk)?;
    desk.step(30);
    desk.studio.run(Action::Play)?;
    desk.land();
    assert_eq!(desk.studio.status, "Stopped · nothing was punched in");
    assert_eq!(desk.studio.doc, before);
    assert_eq!(desk.studio.history.done(), steps);
    assert_eq!(desk.studio.cursor, 0);
    let folder = desk.dir.path().join("Audio Files");
    assert_eq!(std::fs::read_dir(folder)?.count(), 0);
    // Without an armed track it is ordinary playback.
    desk.arm(&[1]);
    quick(&mut desk)?;
    assert!(desk.studio.tape.live.is_none() && desk.studio.playback.is_some());
    Ok(())
}
#[test]
fn a_punch_still_open_ends_with_the_pass() -> Result<()> {
    let mut desk = Desk::new()?;
    desk.arm(&[2, 3]);
    // Record is pressed ahead of Play, so the pass begins inside a punch.
    desk.studio.tape.mode = Mode::Quick;
    desk.studio.press_record()?;
    quick(&mut desk)?;
    assert!(!desk.studio.tape.ready);
    desk.step(20);
    desk.studio.run(Action::Record)?;
    desk.step(20);
    desk.studio.run(Action::Record)?;
    desk.step(20);
    desk.studio.run(Action::Stop)?;
    desk.land();
    for track in [2, 3] {
        let clips = desk.clips(track);
        assert_eq!((clips.len(), clips[0].start), (2, 0));
        // Nothing lies beside them to fade into.
        assert!(clips.iter().all(|c| c.fades.is_none()));
        assert!(clips[1].frames > 4000);
    }
    Ok(())
}
#[test]
fn both_sides_of_a_split_pair_get_the_same_punches() -> Result<()> {
    let mut desk = Desk::new()?;
    split_pair(&mut desk)?;
    desk.arm(&[1]);
    let pair = |desk: &Desk| {
        let doc = desk.studio.doc.as_ref().unwrap();
        doc.linked((0..doc.tracks.len()).filter(|&i| desk.studio.arm.has(i)))
    };
    let tracks = pair(&desk);
    assert_eq!(tracks.len(), 2);
    quick(&mut desk)?;
    desk.step(20);
    punch(&mut desk, 20)?;
    desk.step(5);
    desk.studio.run(Action::Stop)?;
    desk.land();
    let shape = |i: usize| {
        let clips = desk.clips(i).iter();
        let shape = clips.map(|c| (c.start, c.frames, c.fades));
        shape.collect::<Vec<_>>()
    };
    let sides = tracks.into_iter().map(shape).collect::<Vec<_>>();
    assert!(!sides[0].is_empty());
    assert_eq!(sides[0], sides[1]);
    Ok(())
}
#[test]
fn an_input_lost_before_any_punch_is_told() -> Result<()> {
    // Unless the pass was stopped before.
    for (stopped, told) in [
        (false, "Error · the input device stopped"),
        (true, "Stopped · nothing was punched in"),
    ] {
        let mut desk = Desk::new()?;
        desk.arm(&[1]);
        quick(&mut desk)?;
        desk.step(20);
        if stopped {
            desk.studio.run(Action::Stop)?;
        }
        desk.studio.ears.unplug();
        desk.land();
        assert_eq!(desk.studio.status, told);
    }
    Ok(())
}
#[test]
fn an_output_lost_before_any_punch_is_told_without_the_writer() -> Result<()> {
    for slow in [false, true] {
        let mut desk = Desk::new()?;
        desk.arm(&[1]);
        quick(&mut desk)?;
        desk.step(20);
        let live = desk.studio.tape.live.as_ref().unwrap();
        live.take.as_ref().unwrap().audio().shared().hold(slow);
        desk.studio.ears.unplug_output();
        desk.wait();
        let status = &desk.studio.status;
        assert!(
            status.starts_with("Error · the playback device failed"),
            "{slow}: {status}"
        );
    }
    Ok(())
}
/// A TrackPunch pass that records these tracks and has punched none.
fn by_track(desk: &mut Desk, tracks: &[usize]) -> Result<()> {
    desk.studio.tape.mode = Mode::Track;
    for &i in tracks {
        desk.studio.arm(i, arm::Press::Punch(arm::Reach::One));
    }
    desk.studio.press_record()?;
    desk.rig = Rig::new(4, RATE, 256);
    desk.studio.run(Action::Play)
}
#[test]
fn each_track_is_punched_by_its_own_button() -> Result<()> {
    let mut desk = Desk::new()?;
    by_track(&mut desk, &[1, 2, 3])?;
    let at = |desk: &Desk| desk.studio.tape.live.as_ref().unwrap().at;
    let heard = |desk: &Desk| [1, 2, 3].map(|i| desk.studio.ears.hears(i));
    desk.step(20);
    assert_eq!(heard(&desk), [false; 3]);
    assert_eq!(
        desk.studio.transport_status,
        "Playing · Record Enable punches a track in"
    );
    desk.arm(&[1]);
    let first = at(&desk);
    desk.step(20);
    // It is recorded, and the others play on.
    assert_eq!(heard(&desk), [true, false, false]);
    assert!(desk.studio.replaced(1));
    assert!(!desk.studio.replaced(2));
    desk.arm(&[2]);
    let second = at(&desk);
    desk.step(20);
    desk.arm(&[1]);
    let third = at(&desk);
    desk.step(20);
    assert_eq!(heard(&desk), [false, true, false]);
    // Record punches all that are armed out and in again at one moment.
    desk.arm(&[1]);
    let fourth = at(&desk);
    desk.step(20);
    desk.studio.run(Action::Record)?;
    let fifth = at(&desk);
    desk.step(20);
    assert_eq!(heard(&desk), [false; 3]);
    desk.studio.run(Action::Record)?;
    let sixth = at(&desk);
    desk.step(20);
    assert_eq!(heard(&desk), [true, true, false]);
    desk.studio.run(Action::Stop)?;
    desk.land();
    assert_eq!(desk.studio.status, "Recorded 2 tracks");
    let spans = |i: usize| {
        let clips = desk.clips(i).iter();
        clips
            .map(|c| (c.start, c.start + c.frames))
            .collect::<Vec<_>>()
    };
    let [kick, snare] = [1, 2].map(spans);
    assert_eq!((kick.len(), snare.len()), (3, 2));
    assert_eq!(kick[..2], [(first, third), (fourth, fifth)]);
    assert_eq!(snare[0], (second, fifth));
    assert_eq!([kick[2].0, snare[1].0], [sixth; 2]);
    let names = desk
        .clips(1)
        .iter()
        .map(clip_list::title)
        .collect::<Vec<_>>();
    assert_eq!(names, ["Kick_01-01", "Kick_01-02", "Kick_01-03"]);
    // In time with the session, as the cable carries it.
    for clip in desk.clips(1) {
        let taken = desk.audio(clip);
        let off = taken.iter().zip(&desk.music[clip.start as usize..]);
        assert!(off.filter(|(a, b)| **a != b[0]).count() < 3);
    }
    // The track that was never punched leaves no file.
    assert!(desk.clips(3).is_empty());
    let folder = desk.dir.path().join("Audio Files");
    let files = std::fs::read_dir(folder)?.map(|f| Ok(f?.file_name().into_string().unwrap()));
    let files = files.collect::<Result<BTreeSet<_>>>()?;
    assert_eq!(
        files,
        ["Kick_01.wav", "Snare_01.wav"].map(String::from).into()
    );
    desk.studio.run(Action::Undo(false))?;
    assert!(desk.clips(1).is_empty() && desk.clips(2).is_empty());
    Ok(())
}
#[test]
fn a_pass_can_begin_with_the_armed_tracks_punched() -> Result<()> {
    let mut desk = Desk::new()?;
    desk.studio.tape.mode = Mode::Track;
    // A plain click makes a track ready to be punched too.
    desk.arm(&[1]);
    desk.studio.arm(2, arm::Press::Punch(arm::Reach::One));
    desk.record()?;
    desk.step(1);
    assert!(desk.studio.ears.hears(1) && !desk.studio.ears.hears(2));
    desk.step(20);
    let frame = desk.studio.cursor;
    let ctx = egui::Context::default();
    keypad::tests::frame(&ctx, &mut desk.studio, 1., vec![keypad::tests::key('E')]);
    assert!(desk.studio.memory.dialog.is_none());
    desk.arm(&[2]);
    desk.step(20);
    desk.studio.run(Action::Stop)?;
    desk.land();
    assert!(
        desk.studio
            .doc
            .as_ref()
            .unwrap()
            .locations
            .iter()
            .any(|l| l.start == frame && l.name == "Marker 1")
    );
    let [kick, snare] = [1, 2].map(|i| desk.clips(i)[0].clone());
    assert_eq!(kick.start, 0);
    assert!(snare.start > 4000 && kick.start + kick.frames == snare.start + snare.frames);
    // Without the Record button a pass plays, until it is pressed.
    desk.rig = Rig::new(4, RATE, 256);
    desk.studio.cursor = 0;
    desk.studio.run(Action::Play)?;
    desk.step(10);
    assert!(!desk.studio.tape.live.as_ref().unwrap().records_now());
    assert_eq!(
        desk.studio.cursor,
        desk.studio.tape.live.as_ref().unwrap().at
    );
    assert_eq!(
        desk.studio.midi_playhead_ink(),
        egui::Color32::from_rgb(82, 150, 255)
    );
    // A button does nothing by itself then.
    desk.arm(&[1, 1]);
    assert!(!desk.studio.tape.live.as_ref().unwrap().records_now());
    desk.studio.run(Action::Record)?;
    assert!(desk.studio.tape.live.as_ref().unwrap().records_now());
    assert_eq!(
        desk.studio.midi_playhead_ink(),
        egui::Color32::from_rgb(254, 60, 60)
    );
    desk.studio.run(Action::Cancel)?;
    desk.land();
    assert_eq!((desk.clips(1), desk.clips(2)), (&[kick][..], &[snare][..]));
    Ok(())
}
#[test]
fn a_pass_punches_only_the_tracks_that_it_records() -> Result<()> {
    let mut desk = Desk::new()?;
    by_track(&mut desk, &[1])?;
    desk.step(10);
    desk.arm(&[2]);
    assert!(
        desk.studio.status.contains("before Play"),
        "{}",
        desk.studio.status
    );
    for press in [
        arm::Press::Punch(arm::Reach::One),
        arm::Press::Safe(arm::Reach::One),
    ] {
        desk.studio.arm(1, press);
        assert!(desk.studio.status.ends_with(BUSY));
    }
    // All of them means those.
    let all = arm::Press::Record(arm::Reach::Every);
    desk.studio.arm(1, all);
    let armed = |desk: &Desk| {
        (0..4)
            .filter(|&i| desk.studio.arm.has(i))
            .collect::<Vec<_>>()
    };
    assert_eq!(armed(&desk), [1]);
    desk.studio.arm(1, all);
    assert!(armed(&desk).is_empty());
    // With no punch left the button stays as it was.
    let live = desk.studio.tape.live.as_mut().unwrap();
    live.lanes[0].punches.done.resize(200, mark(0)..mark(0));
    desk.arm(&[1]);
    assert!(armed(&desk).is_empty() && desk.studio.status.contains("200 punches"));
    // A stopping pass takes no more punches.
    desk.studio.run(Action::Stop)?;
    desk.studio.tape.live.as_mut().unwrap().lanes[0]
        .punches
        .done
        .clear();
    desk.arm(&[1]);
    assert!(armed(&desk).is_empty() && desk.studio.status.ends_with(BUSY));
    desk.land();
    assert_eq!(desk.studio.status, "Stopped · nothing was punched in");
    Ok(())
}
#[test]
fn one_button_punches_both_sides_of_a_split_pair() -> Result<()> {
    let mut desk = Desk::new()?;
    split_pair(&mut desk)?;
    by_track(&mut desk, &[1])?;
    assert_eq!(desk.studio.tape.live.as_ref().unwrap().lanes.len(), 2);
    desk.step(20);
    desk.arm(&[1]);
    desk.step(20);
    desk.arm(&[1]);
    desk.step(10);
    desk.studio.run(Action::Stop)?;
    desk.land();
    assert_eq!(desk.studio.status, "Recorded 2 tracks");
    let doc = desk.studio.doc.as_ref().unwrap();
    let sides = doc.linked([1]).into_iter().map(|i| {
        let clip = &doc.tracks[i].clips[0];
        (clip.start, clip.frames)
    });
    let sides = sides.collect::<BTreeSet<_>>();
    assert_eq!(sides.len(), 1);
    Ok(())
}
fn mark(at: u64) -> Mark {
    Mark { at, taken: at }
}
#[test]
fn a_pass_holds_so_many_punches() -> Result<()> {
    let mut punches = Punches::default();
    for n in 0..200 {
        punches.press(mark(n * 10))?;
        punches.press(mark(n * 10 + 5))?;
    }
    assert!(punches.press(mark(5000)).is_err() && punches.open.is_none());
    assert_eq!(punches.list(5000).count(), 200);
    Ok(())
}
#[test]
fn the_record_key_punches_and_space_ends_the_pass() -> Result<()> {
    use egui::{Key, Modifiers};
    let mut desk = Desk::new()?;
    desk.arm(&[1]);
    quick(&mut desk)?;
    desk.step(10);
    let press = |desk: &mut Desk, key| {
        let event = |pressed| egui::Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        let input = egui::RawInput {
            events: vec![event(true), event(false)],
            ..Default::default()
        };
        let _ = desk
            .ctx
            .clone()
            .run(input, |ctx| desk.studio.stop_keys(ctx));
        let live = desk.studio.tape.live.as_ref().unwrap();
        (live.records_now(), live.stopping.is_some())
    };
    assert_eq!(press(&mut desk, Key::F12), (true, false));
    desk.step(20);
    assert_eq!(press(&mut desk, Key::F12), (false, false));
    desk.step(5);
    assert_eq!(press(&mut desk, Key::Space), (false, true));
    desk.land();
    assert_eq!(desk.clips(1).len(), 1);
    Ok(())
}
#[test]
fn a_held_key_counts_once() -> Result<()> {
    use egui::{Event, Key, Modifiers};
    let ctx = egui::Context::default();
    let frame = |own: Option<Key>, modifiers| {
        let event = |key| Event::Key {
            key,
            physical_key: None,
            pressed: true,
            // egui itself tells which ones repeat.
            repeat: false,
            modifiers,
        };
        let input = egui::RawInput {
            events: own.map(event).into_iter().collect(),
            ..Default::default()
        };
        let mut seen = [false; 2];
        let _ = ctx.run(input, |ctx| {
            seen = ctx.input_mut(|i| [record_key(i), play_key(i)]);
            // A repeat is no news to anything else either.
            assert!(!ctx.input(|i| own.is_some_and(|k| i.key_pressed(k))));
        });
        seen
    };
    assert_eq!(frame(Some(Key::F12), Modifiers::NONE), [true, false]);
    assert_eq!(frame(Some(Key::F12), Modifiers::NONE), [false; 2]);
    assert_eq!(frame(Some(Key::Space), Modifiers::COMMAND), [true, false]);
    // Control is let go first.
    assert_eq!(frame(Some(Key::Space), Modifiers::NONE), [false; 2]);
    Ok(())
}
#[test]
fn a_punch_trades_the_recording_for_the_input_before_the_next_frame() -> Result<()> {
    for (split, own) in [(false, vec![1]), (true, vec![])] {
        let mut desk = Desk::new()?;
        if split {
            split_pair(&mut desk)?;
        }
        by_track(&mut desk, &[1])?;
        desk.step(20);
        let own = match split {
            true => desk.studio.doc.as_ref().unwrap().linked([1]),
            false => own.into_iter().collect(),
        };
        for on in [true, false, true] {
            // The gates and mutes, with no frame of the window in between.
            desk.arm(&[1]);
            for &i in &own {
                assert_eq!(desk.studio.ears.open(i), on);
                assert_eq!(desk.studio.replaced(i), on);
            }
            desk.step(5);
        }
        // Both sides are set within one change, which is over by now.
        let changes = desk.studio.ears.changes();
        desk.studio.run(Action::Record)?;
        assert_eq!(desk.studio.ears.changes(), changes + 2);
        assert!(own.iter().all(|&i| !desk.studio.ears.open(i)));
        desk.studio.run(Action::Cancel)?;
        desk.land();
    }
    Ok(())
}
#[test]
fn a_pass_that_could_not_start_still_records_on_the_next_try() -> Result<()> {
    for mode in [Mode::Normal, Mode::Track] {
        let mut desk = Desk::new()?;
        desk.studio.tape.mode = mode;
        desk.arm(&[1, 2]);
        let input = desk.studio.doc.as_mut().unwrap().tracks[2].input.take();
        desk.studio.press_record()?;
        assert!(desk.studio.run(Action::Play).is_err());
        assert!(desk.studio.tape.ready && desk.studio.tape.live.is_none());
        desk.studio.doc.as_mut().unwrap().tracks[2].input = input;
        desk.rig = Rig::new(4, RATE, 256);
        desk.studio.run(Action::Play)?;
        assert!(desk.studio.tape.live.as_ref().unwrap().records_now());
        assert!(!desk.studio.tape.ready);
        desk.studio.run(Action::Cancel)?;
        desk.land();
    }
    Ok(())
}
#[test]
fn a_track_armed_before_the_mode_stays_ready_all_through_the_pass() -> Result<()> {
    let mut desk = Desk::new()?;
    // Not enabled for TrackPunch, only armed.
    desk.arm(&[1]);
    desk.studio.tape.mode = Mode::Track;
    desk.record()?;
    desk.step(20);
    let ready = |desk: &Desk| desk.studio.ears.ready(1);
    assert!(ready(&desk));
    desk.arm(&[1]);
    desk.step(20);
    assert!(ready(&desk) && !desk.studio.ears.hears(1));
    let lamp = desk.studio.arm.lamp_now(1, None, &desk.studio.tape);
    assert!(lamp.punch && !lamp.now);
    desk.arm(&[1]);
    assert!(desk.studio.ears.open(1));
    desk.studio.run(Action::Cancel)?;
    desk.land();
    Ok(())
}
#[test]
fn a_surface_shows_that_record_is_down() -> Result<()> {
    use brotools_surface::Button;
    for down in [false, true] {
        let mut desk = Desk::new()?;
        desk.studio.tape.mode = Mode::Track;
        desk.studio.arm(1, arm::Press::Punch(arm::Reach::One));
        if down {
            desk.studio.press_record()?;
        }
        desk.rig = Rig::new(4, RATE, 256);
        desk.studio.run(Action::Play)?;
        desk.step(10);
        assert!(!desk.studio.tape.live.as_ref().unwrap().records_now());
        let lights = desk.studio.shown().lights;
        assert_eq!(lights.contains(&Button::Record), down);
        desk.studio.run(Action::Cancel)?;
        desk.land();
    }
    Ok(())
}
#[test]
fn every_track_tells_its_own_missing_punches() -> Result<()> {
    let mut desk = Desk::new()?;
    desk.arm(&[1, 2]);
    quick(&mut desk)?;
    desk.step(20);
    punch(&mut desk, 20)?;
    let live = desk.studio.tape.live.as_mut().unwrap();
    let far = mark(10_000_000)..mark(10_000_100);
    live.lanes[0]
        .punches
        .done
        .extend([far.clone(), far.clone()]);
    live.lanes[1].punches.done.insert(0, far);
    desk.studio.run(Action::Stop)?;
    desk.land();
    let status = &desk.studio.status;
    for told in ["Kick: no audio in punch 2, 3", "Snare: no audio in punch 1"] {
        assert!(status.contains(told), "{status}");
    }
    assert_eq!((desk.clips(1).len(), desk.clips(2).len()), (1, 1));
    Ok(())
}
#[test]
fn a_cancelled_pass_keeps_no_punch() -> Result<()> {
    let mut desk = Desk::new()?;
    desk.arm(&[1]);
    let before = desk.studio.doc.clone();
    quick(&mut desk)?;
    desk.step(10);
    punch(&mut desk, 20)?;
    desk.studio.run(Action::Cancel)?;
    desk.land();
    assert_eq!(desk.studio.status, "Recording canceled");
    assert_eq!((desk.studio.cursor, &desk.studio.doc), (0, &before));
    let folder = desk.dir.path().join("Audio Files");
    assert_eq!(std::fs::read_dir(folder)?.count(), 0);
    Ok(())
}
#[test]
fn a_cancelled_pass_returns_to_its_start_and_not_to_the_pre_roll() -> Result<()> {
    for (follows, punched) in [(false, true), (true, true), (false, false), (true, false)] {
        let mut desk = Desk::new()?;
        desk.arm(&[1]);
        desk.studio.preferences.follows = follows;
        desk.studio.cursor = 10_000;
        desk.studio.rolls.amounts = [4000, 0];
        desk.studio.rolls.on = [true, false];
        quick(&mut desk)?;
        desk.step(30);
        if punched {
            punch(&mut desk, 20)?;
        }
        let marker = desk.studio.dynamic.at;
        desk.studio.run(Action::Cancel)?;
        desk.land();
        assert_eq!(desk.studio.dynamic.at, marker, "{follows} {punched}");
        assert_eq!(desk.studio.status == "Recording canceled", punched);
        assert_eq!(desk.studio.cursor, 10_000, "{follows} {punched}");
        // A mere Stop follows, also without a punch.
        desk.studio.run(Action::Seek(10_000))?;
        quick(&mut desk)?;
        desk.step(60);
        if punched {
            punch(&mut desk, 20)?;
        }
        desk.studio.run(Action::Stop)?;
        desk.land();
        let at = desk.studio.cursor;
        assert_eq!(at > 12_000, follows, "{at} {punched}");
    }
    Ok(())
}
#[test]
fn a_punch_without_audio_is_told_and_the_recording_kept() -> Result<()> {
    for real in [true, false] {
        let mut desk = Desk::new()?;
        desk.arm(&[1]);
        let (before, steps) = (desk.studio.doc.clone(), desk.studio.history.done());
        quick(&mut desk)?;
        desk.step(20);
        if real {
            punch(&mut desk, 20)?;
        }
        // As with an input whose clock runs far too slow.
        let live = desk.studio.tape.live.as_mut().unwrap();
        let far = mark(10_000_000)..mark(10_000_100);
        live.lanes[0].punches.done.push(far);
        desk.studio.run(Action::Stop)?;
        desk.land();
        let status = &desk.studio.status;
        let told = format!("Kick: no audio in punch {}", 1 + usize::from(real));
        assert!(status.contains(&told), "{status}");
        assert!(status.starts_with("Error"), "{status}");
        assert_eq!(desk.clips(1).len(), usize::from(real));
        let folder = desk.dir.path().join("Audio Files");
        assert!(folder.join("Kick_01.wav").exists());
        if !real {
            assert!(status.contains("Recorded 0 tracks") && status.contains("Open "));
            assert_eq!(
                (&desk.studio.doc, desk.studio.history.done()),
                (&before, steps)
            );
        }
    }
    Ok(())
}
#[test]
fn a_punch_that_was_asked_for_never_deletes_the_pass() -> Result<()> {
    for case in 0..3 {
        let mut desk = Desk::new()?;
        desk.arm(&[1]);
        quick(&mut desk)?;
        desk.step(20);
        desk.studio.press_record()?;
        match case {
            // In and out again before the next block.
            0 => {
                desk.studio.press_record()?;
                desk.studio.run(Action::Stop)?;
            }
            1 => desk.studio.run(Action::Stop)?,
            _ => desk.studio.ears.unplug(),
        }
        desk.land();
        let status = &desk.studio.status;
        assert!(!status.contains("nothing was punched in"), "{status}");
        let file = desk.dir.path().join("Audio Files/Kick_01.wav");
        assert!(file.exists(), "{case}: {status}");
        if desk.clips(1).is_empty() {
            assert!(status.contains("Kick: no audio in punch 1"), "{status}");
            assert!(status.contains("Open "), "{status}");
        }
        assert!(case != 0 || desk.clips(1).is_empty());
    }
    Ok(())
}
#[test]
fn a_pass_starts_at_the_cursor_even_at_the_end_of_the_session() -> Result<()> {
    for ahead in [false, true] {
        let mut desk = Desk::new()?;
        desk.arm(&[1]);
        let end = desk.studio.end;
        desk.studio.cursor = end;
        desk.studio.tape.ready = ahead;
        quick(&mut desk)?;
        assert_eq!(desk.studio.tape.live.as_ref().unwrap().start, end);
        desk.step(20);
        if !ahead {
            desk.studio.press_record()?;
        }
        desk.step(20);
        desk.studio.run(Action::Stop)?;
        desk.land();
        let [clip] = desk.clips(1) else { panic!() };
        assert!(clip.start >= end && clip.frames > 4000);
        assert!(ahead == (clip.start == end));
    }
    Ok(())
}
#[test]
fn the_cursor_stays_inside_the_session_after_a_pass_beyond_its_end() -> Result<()> {
    let mut desk = Desk::new()?;
    desk.arm(&[1]);
    desk.studio.preferences.follows = true;
    let end = desk.studio.end;
    desk.studio.cursor = end;
    quick(&mut desk)?;
    desk.step(20);
    assert!(desk.studio.cursor > end);
    desk.studio.run(Action::Stop)?;
    desk.land();
    assert_eq!((desk.studio.cursor, desk.studio.end), (end, end));
    Ok(())
}
/// Lays and softens punches on Kick, over these clips.
fn softened(old: &[Range<u64>], locked: usize, punches: &[Range<u64>]) -> Result<Vec<Clip>> {
    let desk = Desk::new()?;
    let mut doc = desk.studio.doc.clone().unwrap();
    let part = |r: &Range<u64>| {
        let mut clip = desk.clips(0)[0].clone();
        (clip.start, clip.offset, clip.frames) = (r.start, r.start, r.end - r.start);
        clip
    };
    doc.tracks[1].clips = old.iter().map(part).collect();
    if locked < old.len() {
        doc.toggle_edit_lock(&BTreeSet::from([(1, locked)]))?;
    }
    let mut file = part(&(0..40_000));
    file.media = "Audio Files/Kick_01.wav".into();
    let cuts = punches.iter().map(|r| {
        let mut clip = part(r);
        clip.media.clone_from(&file.media);
        clip
    });
    let new = [(1, cuts.collect::<Vec<_>>())];
    lay(&mut doc, &new)?;
    soften(&mut doc, &new, &[(1, file)], 480);
    let mut clips = std::mem::take(&mut doc.tracks[1].clips);
    clips.sort_by_key(|c| (c.start, c.frames));
    Ok(clips)
}
#[test]
fn a_fade_never_reaches_into_a_punch() -> Result<()> {
    let hard = |clips: &[Clip]| clips.iter().all(|c| c.fades.is_none());
    let spans = |clips: &[Clip]| {
        let spans = clips.iter().map(|c| c.start..c.start + c.frames);
        spans.collect::<Vec<_>>()
    };
    // A locked clip keeps another one under the punch, and it ends there.
    let old = [0..7200, 8160..8640];
    let clips = softened(&old, 1, std::slice::from_ref(&(4800..9600)))?;
    assert!(hard(&clips));
    assert_eq!(spans(&clips), [0..7200, 4800..9600, 8160..8640]);
    // Silence between two punches stays silent, and they do not blend.
    for next in [4800, 5000, 5500] {
        let punches = [1000..4800, next..9600];
        let clips = softened(&[], 9, &punches)?;
        assert!(hard(&clips));
        assert_eq!(spans(&clips), punches);
    }
    // With a recording between them, only what has room fades.
    let all = 0..30_000;
    let clips = softened(std::slice::from_ref(&all), 9, &[1000..4800, 5000..9600])?;
    assert_eq!(spans(&clips)[1..4], [520..4800, 4800..5000, 5000..10_080]);
    let clips = softened(&[all], 9, &[1000..4800, 5500..9600])?;
    let spans = spans(&clips);
    assert_eq!(spans[1..4], [520..5280, 4800..5500, 5500..10_080]);
    let fades = clips[1].fades.unwrap();
    assert_eq!((fades.fade_in, fades.fade_out), (480, 480));
    Ok(())
}
#[test]
fn punches_follow_the_corrected_recording() -> Result<()> {
    let desk = Desk::new()?;
    let mut take = TrackTake {
        track: 1,
        path: "Kick_01 in time.wav".into(),
        right: None,
        original: Some("Kick_01.wav".into()),
        warp: None,
        start: 5000,
        lead: 800,
        span: u64::MAX,
        rate: RATE,
        passes: None,
        partial: false,
        cause: String::new(),
        kept: 0,
        notices: String::new(),
    };
    // Ten minutes and a minute more, on an input off by 100 ppm.
    for ppm in [100., -100.] {
        let step = 1. + ppm * 1e-6;
        take.warp = Some(retime::Warp {
            origin: 800.25,
            lead: 800,
            step,
        });
        let mut whole = desk.clips(0)[0].clone();
        (whole.start, whole.offset, whole.frames) = (5000, 800, 31_680_000);
        let taken = |n: f64| (800.25 + n * step).round() as u64;
        let punches = [
            taken(28_800_000.)..taken(28_848_000.),
            taken(31_600_000.)..u64::MAX,
        ];
        let mut new = [(1, vec![whole])];
        let punches = Cuts::from([(1, punches.to_vec())]);
        assert!(cut(&mut new, &[take.clone()], &punches).is_empty());
        let got = new[0].1.iter().map(|c| (c.start, c.offset, c.frames));
        let wanted = [
            (28_805_000, 28_800_800, 48_000),
            (31_605_000, 31_600_800, 80_000),
        ];
        for (got, wanted) in got.zip(wanted) {
            assert!(got.0.abs_diff(wanted.0) < 2 && got.1.abs_diff(wanted.1) < 2);
            assert!(got.2.abs_diff(wanted.2) < 3);
        }
        assert_eq!(new[0].1[1].start + new[0].1[1].frames, 31_685_000);
    }
    Ok(())
}
#[test]
fn the_first_block_of_a_pass_holds_one_source_only() -> Result<()> {
    for ahead in [false, true] {
        let mut desk = Desk::new()?;
        let doc = desk.studio.doc.as_mut().unwrap();
        // Snare holds a recording, and its input is never quiet.
        doc.tracks[2].clips = std::mem::take(&mut doc.tracks[0].clips);
        doc.tracks[2].mute = false;
        let music = doc.tracks[2].clips[0].clone();
        desk.arm(&[2]);
        desk.studio.tape.ready = ahead;
        quick(&mut desk)?;
        // No frame of the window comes between.
        let ends = desk.ends.clone();
        let mut ends = ends.borrow_mut();
        let (Some(stage), Some(intake)) = &mut *ends else {
            panic!()
        };
        let mut heard = vec![];
        for _ in 0..40 {
            let out = desk.rig.turn(
                |out, time, now| stage.render(out, time, now),
                |data, now, late| intake.push(data, now, late),
            );
            heard.extend(out.as_chunks::<4>().0.iter().map(|f| f[0]));
        }
        let played = desk.audio(&music);
        let near = |a: f32, b: f32| (a - b).abs() < 1e-3;
        // The backing is noise, far from a scaled copy of itself.
        let same = (0..5000).filter(|&n| near(heard[n], played[n * 2])).count();
        let input = heard.iter().skip(4000).any(|x| *x != 0.);
        assert!(input);
        assert_eq!(same > 4900, !ahead, "{same}");
        if ahead {
            // The input alone is as even as the signal on its channel.
            let loud = (0..10_000).map(|n| signal(3, n).abs()).fold(0., f32::max);
            assert!(heard.iter().all(|x| x.abs() <= loud + 1e-3));
        }
    }
    Ok(())
}
#[test]
fn play_in_the_transport_ends_a_pass() -> Result<()> {
    use egui::{Event, PointerButton, RawInput};
    let mut desk = Desk::new()?;
    desk.arm(&[1]);
    quick(&mut desk)?;
    desk.step(10);
    let ctx = desk.ctx.clone();
    let mut show = |events| {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(1400., 900.))),
            events,
            ..Default::default()
        };
        // The main window and the floating one draw the same controls.
        let _ = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let at = egui::pos2(100., 100.);
                desk.studio.transport(ui, at, toolbar::Form::Bar);
            });
        });
    };
    show(vec![]);
    show(vec![]);
    let labels = skin::labels(&ctx);
    let pos = ctx.viewport(|v| {
        let all = &v.prev_pass.widgets;
        let mut rects = all.layers().flat_map(|(_, rects)| rects);
        let play = rects.find(|r| labels.get(&r.id).is_some_and(|s| s == "Play"));
        play.expect("Play").rect.center()
    });
    show(vec![Event::PointerMoved(pos)]);
    for pressed in [true, false] {
        show(vec![Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        }]);
    }
    assert!(desk.studio.tape.live.as_ref().unwrap().stopping.is_some());
    desk.land();
    Ok(())
}
#[test]
fn many_punches_draw_only_their_own_columns() -> Result<()> {
    let mut desk = Desk::new()?;
    desk.arm(&[1]);
    quick(&mut desk)?;
    // An hour with 200 punches, all in view.
    let live = desk.studio.tape.live.as_mut().unwrap();
    let hour = 3600 * u64::from(RATE);
    live.at = hour;
    live.lanes[0].loud = vec![[0.5; 2]; 72_000];
    let each = hour / 200;
    let parts = (0..200).map(|n| mark(n * each)..mark(n * each + each / 2));
    live.lanes[0].punches.done = parts.collect();
    let (asked, bars) = (std::cell::Cell::new(0), std::cell::Cell::new(0));
    let lane = Rect::from_min_size(egui::Pos2::ZERO, vec2(1000., 50.));
    let out = desk.ctx.clone().run(Default::default(), |ctx| {
        let p = ctx.layer_painter(egui::LayerId::background());
        asked.set(0);
        live.draw(&p, 1, lane, |f| {
            asked.set(asked.get() + 1);
            (f as f64 / hour as f64 * 1000.) as f32
        });
    });
    bars.set(out.shapes.len());
    assert!(asked.get() < 200_000, "{}", asked.get());
    assert!(bars.get() > 400);
    desk.studio.run(Action::Cancel)?;
    desk.land();
    Ok(())
}
#[test]
fn inputs_heard_before_a_pass_fall_silent_with_its_start() -> Result<()> {
    for more in [&[3][..], &[1, 3], &[1, 3, 1]] {
        let mut desk = Desk::new()?;
        let doc = desk.studio.doc.as_mut().unwrap();
        doc.tracks[2].mute = false;
        doc.tracks[0].clips.clear();
        desk.arm(&[2]);
        desk.poll();
        desk.step(40);
        // The strips for another track may still wait for their turn.
        for &track in more {
            desk.poll();
            desk.arm(&[track]);
        }
        desk.studio.tape.mode = Mode::Quick;
        desk.studio.run(Action::Play)?;
        let ends = desk.ends.clone();
        let mut ends = ends.borrow_mut();
        let (Some(stage), Some(intake)) = &mut *ends else {
            panic!()
        };
        let mut heard = vec![];
        for _ in 0..10 {
            let out = desk.rig.turn(
                |out, time, now| stage.render(out, time, now),
                |data, now, late| intake.push(data, now, late),
            );
            heard.extend(out.as_chunks::<4>().0.iter().map(|f| f[0]));
        }
        // The fade takes 5 ms.
        let last = heard.iter().rposition(|x| *x != 0.);
        assert!(last.is_none_or(|n| n <= 240), "{more:?} {last:?}");
    }
    Ok(())
}
#[test]
fn a_stop_from_a_surface_comes_before_a_later_record() -> Result<()> {
    use brotools_surface::{Button, Event};
    let press = |button| (0, Event::Button { button, down: true });
    for end in [Button::Stop, Button::Play] {
        for first in [false, true] {
            let mut desk = Desk::new()?;
            desk.arm(&[1]);
            quick(&mut desk)?;
            desk.step(20);
            let mut batch = vec![press(end), press(Button::Record)];
            if first {
                batch.reverse();
            }
            assert!(desk.studio.heed_all(batch, true));
            let live = desk.studio.tape.live.as_ref().unwrap();
            assert!(live.stopping.is_some());
            assert_eq!(live.unused(), !first);
            desk.land();
        }
    }
    Ok(())
}

#[test]
fn recordings_tell_when_they_were_made_wherever_the_clips_go() -> Result<()> {
    let mut desk = Desk::new()?;
    let made = |desk: &Desk, clip: &Clip| time(&desk.dir.path().join(&clip.media));
    desk.arm(&[1, 3]);
    desk.studio.cursor = 9000;
    desk.record()?;
    desk.step(60);
    desk.studio.run(Action::Stop)?;
    desk.land();
    let taken = [1, 3].map(|i| desk.clips(i)[0].clone());
    for clip in &taken {
        // The file holds more ahead of the clip, and tells of its own start.
        assert_eq!((clip.start, clip.offset > 0), (9000, true));
        assert_eq!(made(&desk, clip), Some(9000 - clip.offset));
    }
    // Moved before the session is ever saved with it.
    let mut doc = desk.studio.doc.clone().unwrap();
    doc.tracks[1].clips[0].start += 12_345;
    let path = desk.dir.path().join("Moved.brotools");
    desk.studio.save_native(doc, path.clone())?;
    let moved = Session::load(&path)?.tracks[1].clips[0].clone();
    assert_eq!((moved.start, &moved.media), (21_345, &taken[0].media));
    assert_eq!(made(&desk, &moved), Some(9000 - taken[0].offset));

    // Every pass of a loop, counted from the first.
    looped(&mut desk, 9000..57000, 420)?;
    let doc = desk.studio.doc.clone().unwrap();
    let mut passes = doc.tracks.iter().filter(|t| t.name.starts_with("Kick"));
    let pass = |t: &Track| t.clips.iter().find(|c| c.start == 9000).cloned();
    let clips = passes.by_ref().filter_map(pass).collect::<Vec<_>>();
    assert_eq!(clips.len(), 3);
    let first = clips.iter().map(|c| c.offset).min().unwrap();
    for clip in &clips {
        assert_eq!(made(&desk, clip), Some(9000 - first));
        assert_eq!((clip.offset - first) % 48000, 0);
    }

    // Punches share a recording that began with the pass.
    desk.studio.span = None;
    desk.studio.cursor = 60_000;
    quick(&mut desk)?;
    desk.step(20);
    punch(&mut desk, 20)?;
    desk.step(20);
    punch(&mut desk, 20)?;
    desk.step(10);
    desk.studio.run(Action::Stop)?;
    desk.land();
    let punches = desk.clips(1).iter().filter(|c| c.start > 60_000);
    let punches = punches.cloned().collect::<Vec<_>>();
    assert_eq!(punches.len(), 2);
    for clip in &punches {
        assert_eq!(made(&desk, clip), Some(clip.start - clip.offset));
    }
    Ok(())
}
/// Records over this range, with so much to play before and after.
fn rolled(desk: &mut Desk, range: Range<u64>, amounts: [u64; 2]) -> Result<()> {
    desk.studio.span = Some(tools::Span::over(1..=1, &range));
    desk.studio.cursor = range.start;
    (desk.studio.rolls.amounts, desk.studio.rolls.on) = (amounts, [true; 2]);
    desk.record()
}
#[test]
fn a_take_with_pre_and_post_roll_fills_the_selection_only() -> Result<()> {
    let mut desk = Desk::new()?;
    // An old recording lies on the track all along.
    let old = desk.clips(0)[0].clone();
    desk.studio.doc.as_mut().unwrap().tracks[1].clips = vec![old];
    desk.arm(&[1]);
    // One is stopped after its end, one runs out.
    for stopped in [true, false] {
        rolled(&mut desk, 9000..17_000, [4000, 6000])?;
        let mut told = vec![desk.studio.transport_status.clone()];
        let mut furthest = 0;
        for _ in 0..200 {
            desk.step(1);
            let Some(live) = desk.studio.tape.live.as_ref().filter(|l| l.take.is_some()) else {
                break;
            };
            assert_eq!(live.records_now(), (9000..17_000).contains(&live.at));
            furthest = furthest.max(live.at);
            if told.last() != Some(&desk.studio.transport_status) {
                told.push(desk.studio.transport_status.clone());
            }
            if stopped && furthest > 19_000 {
                break;
            }
        }
        told.retain(|t| t != "Finishing the take");
        assert_eq!(told, ["Pre-roll", "Recording", "Post-roll"]);
        assert!(furthest > 19_000 && (stopped || furthest > 22_000));
        if stopped {
            desk.studio.run(Action::Play)?;
        }
        desk.land();
        assert!(
            !desk.studio.status.contains("Partial"),
            "{}",
            desk.studio.status
        );
        let mut clips = desk.clips(1).to_vec();
        clips.sort_by_key(|c| c.start);
        let places = clips
            .iter()
            .map(|c| (c.start, c.frames))
            .collect::<Vec<_>>();
        assert_eq!(places, [(0, 9000), (9000, 8000), (17_000, 31_000)]);
        // It hears the music through the cable.
        let taken = desk.audio(&clips[1]);
        let off = |(x, wanted): (&f32, &[f32; 2])| (x - wanted[0]).abs() > 1e-4;
        let own = taken.iter().zip(&desk.music[9000..]);
        assert!(own.filter(|x| off(*x)).count() < 8);
    }
    Ok(())
}
#[test]
fn a_stop_in_the_pre_roll_leaves_everything_as_it_was() -> Result<()> {
    // An input that goes after that took nothing. One that went before did.
    for (lost, told) in [
        (None, "Stopped before the take began"),
        (Some(false), "Stopped before the take began"),
        (Some(true), "Error · the input device stopped"),
    ] {
        let mut desk = Desk::new()?;
        desk.arm(&[1]);
        let before = desk.studio.doc.clone();
        rolled(&mut desk, 20_000..30_000, [15_000, 0])?;
        desk.step(20);
        let at = desk.studio.tape.live.as_ref().unwrap().at;
        assert!((5000..20_000).contains(&at), "{at}");
        if lost == Some(true) {
            desk.studio.ears.unplug();
        }
        desk.studio.run(Action::Play)?;
        if lost == Some(false) {
            desk.studio.ears.unplug();
        }
        desk.land();
        let status = &desk.studio.status;
        assert!(status.starts_with(told), "{lost:?} {status}");
        assert!(desk.studio.doc == before && desk.studio.cursor == 20_000);
        let folder = desk.dir.path().join("Audio Files");
        assert_eq!(std::fs::read_dir(folder)?.count(), 0);
    }
    Ok(())
}
#[test]
fn a_long_pre_roll_leaves_room_for_fewer_passes() -> Result<()> {
    let mut desk = Desk::new()?;
    desk.arm(&[1]);
    desk.studio.tape.mode = Mode::Loop;
    let (length, before) = (1_000_000, 300_000_000);
    rolled(&mut desk, 400_000_000..400_000_000 + length, [before, 0])?;
    let live = desk.studio.tape.live.as_ref().unwrap();
    let (_, pass) = live.take.as_ref().unwrap().pass_position();
    let count = u64::from(pass.unwrap().1);
    let fits = |count: u64| {
        let own = count * length;
        own + overdub::spare(RATE, 0, true, own, [before, 0]) <= record::riff_limit(1)
    };
    assert!(fits(count) && !fits(count + 1), "{count}");
    desk.studio.run(Action::Cancel)?;
    desk.land();
    Ok(())
}
#[test]
fn a_stop_right_at_the_punch_in_leaves_nothing() -> Result<()> {
    // Of a loop there is a whole pass by then, though it stands there again.
    for looped in [false, true] {
        let mut desk = Desk::new()?;
        desk.arm(&[1]);
        let range = if looped {
            10_240..58_368
        } else {
            10_240..20_480
        };
        if looped {
            desk.studio.tape.mode = Mode::Loop;
        }
        let end = range.end;
        rolled(&mut desk, range, [1024, 0])?;
        let blocks = if looped { 4 + (end - 10_240) / 256 } else { 4 };
        desk.step(blocks as usize);
        desk.studio.run(Action::Stop)?;
        desk.land();
        let folder = desk.dir.path().join("Audio Files");
        assert_eq!(std::fs::read_dir(folder)?.count(), usize::from(looped));
        assert_eq!(desk.clips(1).len(), usize::from(looped));
        if !looped {
            assert_eq!(desk.studio.status, "Stopped before the take began");
        }
    }
    Ok(())
}
#[test]
fn a_stop_waits_for_audio_that_is_still_on_its_way() -> Result<()> {
    let mut desk = Desk::new()?;
    desk.arm(&[1]);
    rolled(&mut desk, 10_240..20_480, [1024, 0])?;
    desk.step(3);
    // The output is a block into the take, and then stops. The input is late.
    let mut held = Vec::new();
    for n in 0..4 {
        if n == 2 {
            desk.studio.run(Action::Stop)?;
        }
        let ends = desk.ends.clone();
        desk.rig.turn(
            |out, time, now| ends.borrow_mut().0.as_mut().unwrap().render(out, time, now),
            |data, now, late| held.push((data.to_vec(), now, late)),
        );
        for _ in 0..20 {
            desk.poll();
            thread::sleep(Duration::from_millis(1));
        }
        let live = desk.studio.tape.live.as_ref().unwrap();
        assert!(live.early && !live.cancelled && live.take.is_some());
    }
    let ends = desk.ends.clone();
    for (data, now, late) in held {
        let mut ends = ends.borrow_mut();
        ends.1.as_mut().unwrap().push(&data, now, late);
    }
    desk.land();
    let [clip] = desk.clips(1) else {
        panic!("{}", desk.studio.status);
    };
    assert_eq!((clip.start, clip.frames), (10_240, 256));
    Ok(())
}
#[test]
fn an_input_that_falls_silent_in_the_pre_roll_is_told() -> Result<()> {
    // Playback comes a block into the take, or stops right at its start.
    // Whoever cancels wants nothing of it.
    let told = "Error · nothing was recorded, as the input never came in";
    let before = "Stopped before the take began";
    for (blocks, end, status) in [
        (2, Action::Stop, told),
        (1, Action::Stop, before),
        (2, Action::Cancel, before),
    ] {
        let mut desk = Desk::new()?;
        desk.arm(&[1]);
        rolled(&mut desk, 10_240..20_480, [1024, 0])?;
        desk.step(3);
        let intake = desk.ends.borrow_mut().1.take();
        desk.step(blocks);
        desk.studio.run(end)?;
        desk.land();
        drop(intake);
        assert_eq!(desk.studio.status, status);
        assert!(desk.clips(1).is_empty());
    }
    Ok(())
}
#[test]
fn a_take_that_ends_in_its_first_block_is_kept() -> Result<()> {
    use crate::multitrack::tests::{await_that, break_off, hold, midway};
    let begin = || -> Result<Desk> {
        let mut desk = Desk::new()?;
        desk.arm(&[1]);
        rolled(&mut desk, 10_240..20_480, [1024, 0])?;
        Ok(desk)
    };
    let early = |desk: &Desk| desk.studio.tape.live.as_ref().unwrap().early;
    let mut desk = begin()?;
    let mut ahead = 0;
    while early(&desk) {
        desk.step(1);
        ahead += 1;
    }
    desk.studio.run(Action::Cancel)?;
    desk.land();
    // Something else may fail too while that block is being added.
    for beside in [false, true] {
        let mut desk = begin()?;
        desk.step(ahead - 1);
        assert!(early(&desk));
        let mut intake = desk.ends.borrow_mut().1.take().unwrap();
        let mut block = None;
        let ends = desk.ends.clone();
        desk.rig.turn(
            |out, time, now| {
                if let Some(stage) = &mut ends.borrow_mut().0 {
                    stage.render(out, time, now);
                }
            },
            |data, now, late| block = Some((data.to_vec(), now, late)),
        );
        let (mut data, now, late) = block.unwrap();
        let last = data.len() - 4;
        data[last..].fill(f32::NAN);
        let live = desk.studio.tape.live.as_ref().unwrap();
        let shared = live.take.as_ref().unwrap().audio().shared();
        hold(&shared, true);
        let adds = thread::spawn(move || {
            intake.push(&data, now, late);
            intake
        });
        await_that(|| midway(&shared));
        if beside {
            break_off(&shared);
        }
        desk.poll();
        // However long the driver takes, within reason.
        thread::sleep(Duration::from_millis(1100));
        desk.poll();
        hold(&shared, false);
        let intake = adds.join().unwrap();
        desk.ends.borrow_mut().1 = Some(intake);
        desk.land();
        assert!(
            desk.studio.status.contains("no sound"),
            "{}",
            desk.studio.status
        );
        let clips = desk.clips(1);
        assert!(clips.len() == 1 && clips[0].start == 10_240 && clips[0].frames < 256);
    }
    Ok(())
}
#[test]
fn a_loop_is_led_into_once() -> Result<()> {
    let mut desk = Desk::new()?;
    desk.arm(&[1]);
    desk.studio.tape.mode = Mode::Loop;
    rolled(&mut desk, 10_000..58_000, [6000, 9000])?;
    let mut lowest = [u64::MAX; 3];
    for _ in 0..460 {
        desk.step(1);
        let live = desk.studio.tape.live.as_ref().unwrap();
        let pass = live.pass as usize - 1;
        lowest[pass] = lowest[pass].min(live.at);
        assert!(live.at < 58_000);
    }
    desk.studio.run(Action::Stop)?;
    desk.land();
    assert!(lowest[0] < 5000 && lowest[1] >= 10_000, "{lowest:?}");
    let clip = &desk.clips(1)[0];
    assert_eq!((clip.start, clip.frames), (10_000, 48_000));
    Ok(())
}
#[test]
fn a_pass_for_punches_is_led_into_unless_it_records_at_once() -> Result<()> {
    for at_once in [false, true] {
        let mut desk = Desk::new()?;
        desk.arm(&[1]);
        desk.studio.tape.mode = Mode::Quick;
        desk.studio.rolls.on = [true; 2];
        desk.studio.rolls.amounts = [4000; 2];
        desk.studio.cursor = 10_000;
        desk.rig = Rig::new(4, RATE, 256);
        desk.studio.tape.ready = at_once;
        desk.studio.run(Action::Play)?;
        let start = if at_once { 10_000 } else { 6000 };
        assert_eq!(desk.studio.tape.live.as_ref().unwrap().start, start);
        desk.studio.run(Action::Cancel)?;
        desk.land();
    }
    Ok(())
}
/// One bar takes two seconds at first.
const BAR: u64 = 2 * RATE as u64;
fn count(desk: &mut Desk) {
    desk.studio.count = count::Count {
        on: true,
        bars: 1,
        recording: false,
    };
}
#[test]
fn a_take_after_a_count_off_lies_where_it_was_played() -> Result<()> {
    // Alone, with a pre-roll, and with one that is cut short by the start.
    for (start, rolls) in [(9000, [0, 0]), (9000, [4000, 6000]), (3000, [4000, 6000])] {
        let mut desk = Desk::new()?;
        desk.arm(&[1]);
        count(&mut desk);
        rolled(&mut desk, start..start + 8000, rolls)?;
        desk.studio.rolls.on = rolls.map(|n| n > 0);
        let first = start.saturating_sub(rolls[0]);
        assert_eq!(desk.studio.transport_status, "Count Off");
        assert_eq!(desk.studio.cursor, first);
        let mut told = vec!["Count Off".to_owned()];
        let mut waited = 0u64;
        while desk
            .studio
            .tape
            .live
            .as_ref()
            .is_some_and(|l| l.take.is_some())
        {
            desk.step(1);
            let studio = &desk.studio;
            let Some(live) = &studio.tape.live else { break };
            if live.counting {
                waited += 256;
                assert!(live.at == first && !live.records_now());
                assert!(live.lanes[0].loud.is_empty());
            }
            if told.last() != Some(&studio.transport_status) {
                told.push(studio.transport_status.clone());
            }
        }
        assert!(waited.abs_diff(BAR) < 5000, "{waited}");
        told.retain(|t| t != "Finishing the take");
        let around = |n: usize, name| (rolls[n] > 0).then_some(name);
        let wanted = [
            Some("Count Off"),
            around(0, "Pre-roll"),
            Some("Recording"),
            around(1, "Post-roll"),
        ];
        assert!(told.iter().eq(wanted.iter().flatten()), "{told:?}");
        desk.land();
        let clip = desk.clips(1)[0].clone();
        assert_eq!((clip.start, clip.frames), (start, 8000));
        let taken = desk.audio(&clip);
        let own = taken.iter().zip(&desk.music[start as usize..]);
        // The input opens over a few milliseconds, but the file is dry.
        assert!(own.filter(|(x, m)| (*x - m[0]).abs() > 1e-4).count() < 8);
    }
    Ok(())
}
#[test]
fn a_stop_in_the_count_off_leaves_nothing() -> Result<()> {
    for quick in [false, true] {
        let mut desk = Desk::new()?;
        desk.arm(&[1]);
        count(&mut desk);
        if quick {
            desk.studio.tape.mode = Mode::Quick;
        }
        let before = desk.studio.doc.clone();
        desk.studio.cursor = 7000;
        match quick {
            true => desk.studio.run(Action::Play)?,
            false => desk.record()?,
        }
        desk.step(30);
        assert!(desk.studio.tape.live.as_ref().unwrap().counting);
        desk.studio.run(Action::Play)?;
        desk.land();
        assert!(desk.studio.doc == before && desk.studio.cursor == 7000);
        let folder = desk.dir.path().join("Audio Files");
        assert_eq!(std::fs::read_dir(folder)?.count(), 0);
    }
    Ok(())
}
#[test]
fn a_loop_is_counted_off_once() -> Result<()> {
    let mut desk = Desk::new()?;
    desk.arm(&[1]);
    count(&mut desk);
    desk.studio.tape.mode = Mode::Loop;
    let range = 0..u64::from(RATE);
    desk.studio.span = Some(tools::Span::over(1..=1, &range));
    desk.record()?;
    // The count-off, a whole pass and most of another.
    desk.step((BAR as usize + 90_000) / 256);
    desk.studio.run(Action::Play)?;
    desk.land();
    let clip = desk.clips(1)[0].clone();
    assert_eq!(clip.start, 0);
    assert!((38_000..46_000).contains(&clip.frames), "{}", clip.frames);
    let taken = desk.audio(&clip);
    let own = taken.iter().zip(&desk.music[..]);
    assert!(own.filter(|(x, m)| (*x - m[0]).abs() > 1e-4).count() < 8);
    Ok(())
}
#[test]
fn a_punch_in_the_count_off_begins_with_the_pass() -> Result<()> {
    let mut desk = Desk::new()?;
    desk.arm(&[1]);
    count(&mut desk);
    desk.studio.tape.mode = Mode::Quick;
    desk.studio.cursor = 6000;
    desk.studio.run(Action::Play)?;
    desk.step(20);
    desk.studio.run(Action::Record)?;
    desk.step((BAR as usize + 12_000) / 256);
    assert_eq!(desk.studio.transport_status, "Recording");
    desk.studio.run(Action::Play)?;
    desk.land();
    let clip = desk.clips(1)[0].clone();
    assert_eq!(clip.start, 6000);
    assert!(clip.frames > 8000, "{}", clip.frames);
    let taken = desk.audio(&clip);
    let own = taken.iter().zip(&desk.music[6000..]);
    assert!(own.filter(|(x, m)| (*x - m[0]).abs() > 1e-4).count() < 8);
    Ok(())
}
#[test]
fn a_punch_that_never_began_is_told_with_its_reason() -> Result<()> {
    for (lost, told) in [
        (false, "Stopped before the take began"),
        (true, "Error · the input device stopped"),
    ] {
        let mut desk = Desk::new()?;
        desk.arm(&[1]);
        count(&mut desk);
        desk.studio.tape.mode = Mode::Quick;
        desk.studio.cursor = 6000;
        let before = desk.studio.doc.clone();
        desk.studio.run(Action::Play)?;
        desk.step(20);
        desk.studio.run(Action::Record)?;
        desk.step(4);
        match lost {
            true => desk.studio.ears.unplug(),
            false => desk.studio.run(Action::Play)?,
        }
        desk.land();
        assert!(
            desk.studio.status.starts_with(told),
            "{}",
            desk.studio.status
        );
        assert!(desk.studio.doc == before && desk.studio.cursor == 6000);
        let folder = desk.dir.path().join("Audio Files");
        assert_eq!(std::fs::read_dir(folder)?.count(), 0);
    }
    Ok(())
}
#[test]
fn a_silent_input_is_no_trouble_of_a_pass_without_a_punch() -> Result<()> {
    let mut desk = Desk::new()?;
    desk.arm(&[1]);
    count(&mut desk);
    desk.studio.preferences.follows = true;
    desk.studio.tape.mode = Mode::Quick;
    desk.studio.run(Action::Play)?;
    let ctrl = desk.studio.playback.as_ref().unwrap().ctrl.clone();
    desk.step(20);
    let intake = desk.ends.borrow_mut().1.take();
    desk.step((BAR as usize + 12_000) / 256);
    desk.studio.run(Action::Play)?;
    desk.land();
    drop(intake);
    assert_eq!(desk.studio.status, "Stopped · nothing was punched in");
    // Playback went on without that input, and the cursor with it.
    assert!(desk.studio.cursor > 12_000);
    assert_eq!(desk.studio.cursor, ctrl.reached());
    Ok(())
}
#[test]
fn playback_is_counted_off_each_time_unless_only_recordings_are() -> Result<()> {
    let mut desk = Desk::new()?;
    count(&mut desk);
    desk.studio.cursor = 2000;
    desk.studio.run(Action::Play)?;
    let left = |desk: &Desk| {
        let p = desk.studio.playback.as_ref().unwrap();
        p.ctrl.waits.load(Relaxed)
    };
    assert_eq!(
        (left(&desk), &*desk.studio.transport_status),
        (BAR, "Count Off")
    );
    desk.step(BAR as usize / 256 - 1);
    assert_eq!((left(&desk), desk.studio.cursor), (256, 2000));
    desk.step(9);
    assert_eq!(
        (left(&desk), &*desk.studio.transport_status),
        (0, "Playing")
    );
    let at = desk.studio.cursor;
    assert_eq!(at, 2000 + 8 * 256);
    // Paused and played again, it is counted off again.
    desk.studio.run(Action::Pause)?;
    desk.step(8);
    desk.studio.run(Action::Play)?;
    assert_eq!(left(&desk), BAR);
    desk.studio.run(Action::Stop)?;
    desk.step(8);
    desk.studio.count.recording = true;
    desk.studio.run(Action::Play)?;
    assert_eq!(
        (left(&desk), &*desk.studio.transport_status),
        (0, "Playing")
    );
    desk.studio.run(Action::Stop)?;
    desk.step(8);
    desk.arm(&[1]);
    desk.record()?;
    assert_eq!(left(&desk), BAR);
    desk.studio.run(Action::Cancel)?;
    desk.land();
    Ok(())
}
#[test]
fn a_recording_tells_that_it_began_with_the_count_off() -> Result<()> {
    let mut desk = Desk::new()?;
    desk.arm(&[1]);
    count(&mut desk);
    desk.studio.span = Some(tools::Span::over(1..=1, &(150_000..152_000)));
    desk.record()?;
    desk.land();
    let clip = desk.clips(1)[0].clone();
    assert_eq!((clip.start, clip.offset > BAR), (150_000, true));
    let file = desk.dir.path().join(&clip.media);
    assert_eq!(time(&file), Some(150_000 - clip.offset));
    Ok(())
}
#[test]
fn a_long_count_off_leaves_room_for_fewer_passes() -> Result<()> {
    let mut desk = Desk::new()?;
    desk.arm(&[1]);
    count(&mut desk);
    desk.studio.count.bars = 99;
    desk.studio.tape.mode = Mode::Loop;
    // Long enough for the file to be the limit, not the number of passes.
    let length = 1_100_000;
    desk.studio.span = Some(tools::Span::over(1..=1, &(0..length)));
    desk.record()?;
    let live = desk.studio.tape.live.as_ref().unwrap();
    let (_, pass) = live.take.as_ref().unwrap().pass_position();
    let count = u64::from(pass.unwrap().1);
    let fits = |count: u64| {
        let own = count * length;
        own + overdub::spare(RATE, 0, true, own, [99 * BAR, 0]) <= record::riff_limit(1)
    };
    assert!(fits(count) && !fits(count + 1), "{count}");
    desk.studio.run(Action::Cancel)?;
    desk.land();
    Ok(())
}
/// Beats last this many microseconds, first and from the second bar on.
fn paced(desk: &mut Desk, ppq: u16, [first, then]: [u32; 2]) -> Result<()> {
    let tempo = |tick, micros: u32| brotools_engine::midi::Event {
        tick,
        status: 255,
        meta: Some(0x51),
        data: micros.to_be_bytes()[1..].to_vec(),
        was: None,
    };
    let studio = &mut desk.studio;
    let mut doc = studio.doc.clone().unwrap();
    doc.song = Some(std::sync::Arc::new(brotools_engine::Song {
        ppq,
        start: 0,
        events: vec![tempo(0, first), tempo(4 * u64::from(ppq), then)],
        spread: vec![],
        was: vec![],
    }));
    studio.refresh(doc, studio.path.clone(), studio.pool.clone())
}
#[test]
fn a_count_off_goes_by_the_tempo_that_holds_where_it_begins() -> Result<()> {
    let mut desk = Desk::new()?;
    // The second bar begins inside the music, at half the speed.
    paced(&mut desk, 480, [50_000, 100_000])?;
    let bar = 9600;
    let bars = rulers::Bars::new(desk.studio.doc.as_ref().unwrap(), &desk.studio.score);
    for (at, frames) in [(0, bar), (bar - 1, bar), (bar, 2 * bar), (bar + 1, 2 * bar)] {
        assert_eq!(bars.lasting(at, 1), (4, frames), "{at}");
    }
    // Many ticks share the frame that the change falls on.
    for ppq in [24_000, 32_767] {
        let mut fine = Desk::new()?;
        paced(&mut fine, ppq, [50_002, 100_000])?;
        let bars = rulers::Bars::new(fine.studio.doc.as_ref().unwrap(), &fine.studio.score);
        for (at, frames) in [(bar - 1, bar), (bar, 2 * bar)] {
            assert_eq!(bars.lasting(at, 1), (4, frames), "{ppq} {at}");
        }
    }
    // What is left is told in the beats it began with.
    count(&mut desk);
    desk.studio.run(Action::Play)?;
    desk.step(20);
    let told = desk.studio.count_shown().text;
    desk.studio.run(Action::Seek(2 * bar))?;
    assert_eq!((&*told, &*desk.studio.count_shown().text), ("-2", "-2"));
    desk.studio.run(Action::Stop)?;
    desk.step(8);
    Ok(())
}
#[test]
fn a_paused_session_goes_on_from_there_behind_a_count_off() -> Result<()> {
    for looped in [false, true] {
        let mut desk = Desk::new()?;
        count(&mut desk);
        if looped {
            desk.studio.cycle.recall(Some(20_000..30_000));
        }
        (desk.studio.rolls.amounts, desk.studio.rolls.on) = ([4000, 0], [true, false]);
        desk.studio.cursor = 20_000;
        desk.studio.run(Action::Play)?;
        let at = |desk: &Desk| desk.studio.playback.as_ref().unwrap().ctrl.cursor();
        assert_eq!(at(&desk), 16_000);
        // In the count, then in the pre-roll, then behind it.
        for blocks in [8, BAR as usize / 256 + 4, BAR as usize / 256 + 20] {
            desk.step(blocks);
            let there = at(&desk);
            desk.studio.run(Action::Pause)?;
            desk.step(8);
            desk.studio.run(Action::Play)?;
            desk.step(1);
            assert!(
                at(&desk).abs_diff(there) <= 256,
                "{looped} {there} {}",
                at(&desk)
            );
        }
        assert!(at(&desk) > 20_000);
        desk.studio.run(Action::Stop)?;
        desk.step(8);
    }
    Ok(())
}
/// Blocks of the first output.
fn listened(desk: &mut Desk, blocks: usize) -> Vec<f32> {
    let mut heard = vec![];
    for _ in 0..blocks {
        let ends = desk.ends.clone();
        let mut ends = ends.borrow_mut();
        desk.rig.turn(
            |out, time, now| {
                ends.0.as_mut().unwrap().render(out, time, now);
                heard.extend(out.as_chunks::<4>().0.iter().map(|f| f[0]));
            },
            |_, _, _| (),
        );
        drop(ends);
        desk.poll();
    }
    heard
}
/// A click track beside silent music, held back by the delay of another track.
/// A beat lasts so many microseconds.
fn clicked(beat: u32) -> Result<Desk> {
    let mut desk = Desk::new()?;
    paced(&mut desk, 480, [beat; 2])?;
    let studio = &mut desk.studio;
    studio.create_click()?;
    let mut doc = studio.doc.clone().unwrap();
    doc.minimum_frames = Some(200_000);
    doc.tracks[0].mute = true;
    doc.tracks[0].inserts = vec![Insert::new("limiter")];
    studio.refresh(doc, studio.path.clone(), studio.pool.clone())?;
    Ok(desk)
}
fn loud(heard: &[f32]) -> bool {
    heard.iter().any(|x| x.abs() > 0.01)
}
#[test]
fn a_count_off_clicks_just_as_the_bars_before_would() -> Result<()> {
    let mut desk = clicked(200_000)?;
    // A beat cuts off what rings of the one before, but not across the end of
    // the count-off. Beats this far apart leave nothing to cut.
    desk.studio.run(Action::Play)?;
    let plain = listened(&mut desk, 500);
    assert!(loud(&plain[..38_400]) && loud(&plain[76_800..]));
    for edited in [false, true] {
        let mut desk = clicked(200_000)?;
        count(&mut desk);
        desk.studio.count.bars = 2;
        desk.studio.cursor = 76_800;
        desk.studio.run(Action::Play)?;
        let mut heard = listened(&mut desk, 100);
        if edited {
            // Another player takes over in the middle of it.
            let studio = &mut desk.studio;
            let mut doc = studio.doc.clone().unwrap();
            doc.tracks[1].name = "Other".into();
            studio.editing.carry = true;
            studio.refresh(doc, studio.path.clone(), studio.pool.clone())?;
        }
        heard.extend(listened(&mut desk, 400));
        let off = plain
            .iter()
            .zip(&heard)
            .position(|(a, b)| (a - b).abs() > 1e-3);
        assert_eq!(off, None, "{edited}");
    }
    Ok(())
}
#[test]
fn a_count_off_has_no_beat_of_the_bar_behind_it() -> Result<()> {
    let mut desk = clicked(2_000_000)?;
    let studio = &mut desk.studio;
    let mut doc = studio.doc.clone().unwrap();
    // A bar of 3/32 lasts 37.5 ticks, and a beat 12000 frames.
    let song = Arc::make_mut(doc.song.as_mut().unwrap());
    song.ppq = 100;
    song.events[1].tick = 400;
    let mut meter = song.events[0].clone();
    (meter.meta, meter.data) = (Some(0x58), vec![3, 5, 24, 8]);
    song.events.insert(1, meter);
    studio.refresh(doc, studio.path.clone(), studio.pool.clone())?;
    count(&mut desk);
    desk.studio.click.when = click::When::CountOff;
    desk.studio.run(Action::Play)?;
    assert_eq!(
        (desk.studio.counted.beats, desk.studio.counted.frames),
        (3, 36_000)
    );
    let heard = listened(&mut desk, 190);
    for beat in heard[..36_000].chunks(12_000) {
        assert!(loud(&beat[..3000]) && !loud(&beat[11_000..]));
    }
    assert!(!loud(&heard[35_000..]));
    Ok(())
}
#[test]
fn a_click_sounds_only_when_it_is_asked_to() -> Result<()> {
    use click::When;
    for (on, when, counts, plays) in [
        (true, When::Always, true, true),
        (true, When::Recording, false, false),
        (true, When::CountOff, true, false),
        (false, When::Always, false, false),
    ] {
        let mut desk = clicked(50_000)?;
        count(&mut desk);
        (desk.studio.click.on, desk.studio.click.when) = (on, when);
        desk.studio.run(Action::Play)?;
        let heard = listened(&mut desk, 75);
        // What still rings behind the last bar is no beat.
        let found = [loud(&heard[..9000]), loud(&heard[11_800..])];
        assert_eq!(found, [counts, plays], "{on} {when:?}");
        desk.studio.run(Action::Stop)?;
        listened(&mut desk, 8);
        // A take has its own rule.
        desk.arm(&[1]);
        desk.record()?;
        let heard = listened(&mut desk, 75);
        let plays = on && when != When::CountOff;
        let found = [loud(&heard[..9000]), loud(&heard[11_800..])];
        assert_eq!(found, [on, plays], "take, {on} {when:?}");
        desk.studio.run(Action::Cancel)?;
        desk.land();
    }
    Ok(())
}
#[test]
fn a_click_can_be_turned_over_while_it_runs() -> Result<()> {
    for bars in [0, 3] {
        let mut desk = clicked(50_000)?;
        count(&mut desk);
        (desk.studio.count.on, desk.studio.count.bars) = (bars > 0, bars);
        desk.studio.run(Action::Play)?;
        assert!(loud(&listened(&mut desk, 10)));
        desk.studio.turn_click();
        listened(&mut desk, 10);
        assert!(!loud(&listened(&mut desk, 30)), "{bars}");
        desk.studio.turn_click();
        assert!(loud(&listened(&mut desk, 20)), "{bars}");
        // Its fader holds in the bars before as well.
        let i = desk.studio.doc.as_ref().unwrap().tracks.len() - 1;
        desk.studio.doc.as_mut().unwrap().tracks[i].mute = true;
        desk.studio.mix();
        listened(&mut desk, 10);
        assert!(!loud(&listened(&mut desk, 20)), "{bars}");
        desk.studio.run(Action::Stop)?;
        listened(&mut desk, 8);
    }
    Ok(())
}
#[test]
fn a_pause_silences_the_count_off() -> Result<()> {
    let mut desk = clicked(50_000)?;
    count(&mut desk);
    desk.studio.run(Action::Play)?;
    assert!(loud(&listened(&mut desk, 10)));
    desk.studio.run(Action::Pause)?;
    listened(&mut desk, 4);
    assert!(!loud(&listened(&mut desk, 40)));
    // It goes on without a count, and without what was left of the last one.
    desk.studio.count.on = false;
    desk.studio.click.when = click::When::Recording;
    desk.studio.update_inserts();
    desk.studio.run(Action::Play)?;
    // The plug-in fades as it is bypassed.
    let heard = listened(&mut desk, 40);
    assert!(!loud(&heard[1024..]));
    Ok(())
}
#[test]
fn a_click_track_is_a_small_aux_input_that_undo_takes_back() -> Result<()> {
    let mut desk = Desk::new()?;
    let before = desk.studio.doc.as_ref().unwrap().tracks.len();
    desk.studio.create_click()?;
    desk.studio.create_click()?;
    let made = &desk.studio.doc.as_ref().unwrap().tracks[before..];
    assert_eq!((&*made[0].name, &*made[1].name), ("Click", "Click 1"));
    for track in made {
        assert!(track.routing.auxiliary && track.pan.unwrap().right.is_none());
        assert_eq!(track.inserts, [Insert::new("click")]);
    }
    assert_eq!(desk.studio.heights[&before], tracks::HEIGHTS[0].1);
    desk.studio.run(Action::Undo(false))?;
    desk.studio.run(Action::Undo(false))?;
    assert_eq!(desk.studio.doc.as_ref().unwrap().tracks.len(), before);
    Ok(())
}
/// Puts these ahead of or behind the click.
fn beside_click(desk: &mut Desk, ahead: &[Insert], behind: &[Insert]) -> Result<usize> {
    let studio = &mut desk.studio;
    let mut doc = studio.doc.clone().unwrap();
    let i = doc.tracks.len() - 1;
    doc.tracks[i].inserts = [ahead, &[Insert::new("click")], behind].concat();
    studio.refresh(doc, studio.path.clone(), studio.pool.clone())?;
    Ok(i)
}
#[test]
fn a_click_goes_on_past_the_last_clip_of_a_take() -> Result<()> {
    // From the start of a session as good as empty, up to the end of a range,
    // and for punches.
    for (range, quick) in [(None, false), (Some(0..60_000), false), (None, true)] {
        let mut desk = clicked(50_000)?;
        let studio = &mut desk.studio;
        let mut doc = studio.doc.clone().unwrap();
        doc.minimum_frames = None;
        for track in &mut doc.tracks {
            track.clips.clear();
        }
        studio.refresh(doc, studio.path.clone(), studio.pool.clone())?;
        desk.arm(&[1]);
        count(&mut desk);
        if quick {
            desk.studio.tape.mode = Mode::Quick;
        }
        if let Some(range) = &range {
            desk.studio.span = Some(tools::Span::over(1..=1, range));
        }
        desk.record()?;
        let heard = listened(&mut desk, 220);
        // One beat lasts 2400 frames.
        let bars = heard[..56_000].chunks(4800);
        for (n, bar) in bars.enumerate() {
            assert!(loud(bar), "{range:?} {quick}: {n}");
        }
        desk.studio.run(Action::Cancel)?;
        desk.land();
    }
    Ok(())
}
/// An edit that playback carries on through, on another player.
fn carried(desk: &mut Desk, edit: impl FnOnce(&mut Session)) -> Result<()> {
    let studio = &mut desk.studio;
    let mut doc = studio.doc.clone().unwrap();
    edit(&mut doc);
    studio.editing.carry = true;
    studio.refresh(doc, studio.path.clone(), studio.pool.clone())
}
/// One that changes nothing to be heard.
fn renamed(desk: &mut Desk) -> Result<()> {
    carried(desk, |doc| doc.tracks[1].name.push('+'))
}
#[test]
fn an_edit_in_the_count_off_loses_no_beat_on_its_way() -> Result<()> {
    let mut dry = Insert::new("space");
    dry.params.insert("mix".into(), 0.);
    let play = |bars, edits: &[usize]| -> Result<Vec<f32>> {
        let mut desk = clicked(200_000)?;
        beside_click(&mut desk, &[], &[dry.clone()])?;
        if bars > 0 {
            count(&mut desk);
            desk.studio.count.bars = bars;
            desk.studio.cursor = 38_400 * u64::from(bars);
        }
        desk.studio.run(Action::Play)?;
        let (mut heard, mut at) = (vec![], 0);
        for &edit in edits {
            heard.extend(listened(&mut desk, edit - at));
            at = edit;
            renamed(&mut desk)?;
        }
        heard.extend(listened(&mut desk, 240 - at));
        Ok(heard)
    };
    let plain = play(0, &[])?;
    // The third beat starts with block 75 and is held back for four. Others
    // are taken over before it, and while it sounds.
    let single = [70, 74, 75, 76, 77, 78, 79, 80, 90, 149].map(|n| vec![n]);
    let several = [
        vec![76, 77],
        vec![75, 76, 77, 78],
        vec![74, 77, 90, 100],
        (60..80).collect(),
    ];
    for edits in single.iter().chain(&several) {
        let heard = play(1, edits)?;
        let off = plain
            .iter()
            .zip(&heard)
            .position(|(a, b)| (a - b).abs() > 1e-3);
        assert_eq!(off, None, "{edits:?}");
    }
    Ok(())
}
#[test]
fn nothing_but_a_click_sounds_in_a_count_off() -> Result<()> {
    let tone = Insert::new("signal");
    for on in [false, true] {
        let mut desk = clicked(50_000)?;
        beside_click(&mut desk, std::slice::from_ref(&tone), &[])?;
        count(&mut desk);
        desk.studio.count.bars = 3;
        desk.studio.click.on = on;
        desk.studio.run(Action::Play)?;
        let mut heard = listened(&mut desk, 40);
        // A control that moves leaves it at that.
        desk.studio.update_inserts();
        heard.extend(listened(&mut desk, 40));
        assert_eq!(loud(&heard), on);
        // The same without the tone.
        let mut desk = clicked(50_000)?;
        count(&mut desk);
        desk.studio.count.bars = 3;
        desk.studio.click.on = on;
        desk.studio.run(Action::Play)?;
        let alone = listened(&mut desk, 80);
        assert!(heard.iter().zip(&alone).all(|(a, b)| (a - b).abs() < 1e-3));
    }
    Ok(())
}
#[test]
fn a_bypassed_click_can_join_the_count_off() -> Result<()> {
    let mut desk = clicked(50_000)?;
    let i = desk.studio.doc.as_ref().unwrap().tracks.len() - 1;
    desk.studio.doc.as_mut().unwrap().tracks[i].inserts[0].bypass = true;
    count(&mut desk);
    desk.studio.count.bars = 3;
    desk.studio.run(Action::Play)?;
    assert!(!loud(&listened(&mut desk, 20)));
    desk.studio.doc.as_mut().unwrap().tracks[i].inserts[0].bypass = false;
    desk.studio.update_inserts();
    assert!(loud(&listened(&mut desk, 20)));
    Ok(())
}
#[test]
fn a_click_behind_a_frozen_insert_counts_off() -> Result<()> {
    for inserts in [1, 2] {
        let mut desk = clicked(50_000)?;
        let i = beside_click(&mut desk, &[Insert::new("eq7")], &[])?;
        let studio = &mut desk.studio;
        let mut doc = studio.doc.clone().unwrap();
        let click = doc.tracks[i].inserts.clone();
        // On an audio track, as others have nothing to freeze.
        doc.tracks[1].inserts = click;
        doc.tracks[1].mute = false;
        doc.tracks[1].frozen = Some(Box::new(brotools_engine::Frozen {
            more: vec![],
            made: 1,
            lead: 0,
            shift: 0,
            inserts,
            clips: vec![],
        }));
        doc.tracks[i].inserts.clear();
        studio.refresh(doc, studio.path.clone(), studio.pool.clone())?;
        count(&mut desk);
        desk.studio.count.bars = 3;
        desk.studio.run(Action::Play)?;
        assert_eq!(loud(&listened(&mut desk, 20)), inserts == 1);
        if inserts == 1 {
            // Its controls are found behind what is frozen.
            desk.studio.turn_click();
            listened(&mut desk, 10);
            assert!(!loud(&listened(&mut desk, 20)));
            desk.studio.turn_click();
            assert!(loud(&listened(&mut desk, 20)));
        }
    }
    Ok(())
}
#[test]
fn an_edit_right_after_the_count_off_leaves_what_rings() -> Result<()> {
    let play = |edited: Option<usize>| -> Result<Vec<f32>> {
        let mut desk = clicked(50_000)?;
        count(&mut desk);
        // Nothing of the session itself sounds.
        desk.studio.click.when = click::When::CountOff;
        desk.studio.run(Action::Play)?;
        let first = edited.unwrap_or(0);
        let mut heard = listened(&mut desk, first);
        if edited.is_some() {
            assert!(desk.studio.playback.as_ref().unwrap().ctrl.reached() > 0);
            let studio = &mut desk.studio;
            let mut doc = studio.doc.clone().unwrap();
            doc.tracks[1].name = "Other".into();
            studio.editing.carry = true;
            studio.refresh(doc, studio.path.clone(), studio.pool.clone())?;
        }
        heard.extend(listened(&mut desk, 60 - first));
        Ok(heard)
    };
    // The bar ends within block 37.
    let plain = play(None)?;
    assert!(plain[38 * 256..].iter().any(|x| x.abs() > 2e-3));
    for block in [38, 39] {
        let heard = play(Some(block))?;
        let off = plain
            .iter()
            .zip(&heard)
            .position(|(a, b)| (a - b).abs() > 1e-4);
        assert_eq!(off, None, "{block}");
    }
    Ok(())
}
/// Has the click wait for the delay of another track, or for nothing.
fn waiting(beat: u32, held: bool) -> Result<Desk> {
    let mut desk = clicked(beat)?;
    let studio = &mut desk.studio;
    let mut doc = studio.doc.clone().unwrap();
    let mut dry = Insert::new("space");
    dry.params.insert("mix".into(), 0.);
    doc.tracks[0].inserts = if held { vec![dry] } else { vec![] };
    studio.refresh(doc, studio.path.clone(), studio.pool.clone())?;
    count(&mut desk);
    Ok(desk)
}
#[test]
fn an_edit_just_before_a_beat_sounds_it_once() -> Result<()> {
    for held in [false, true] {
        // The fourth beat is heard this far into block 112, or 116.
        let at = 28_800 + if held { 1024 } else { 0 };
        let play = |edited: Option<usize>| -> Result<Vec<f32>> {
            let mut desk = waiting(200_000, held)?;
            desk.studio.run(Action::Play)?;
            let first = edited.unwrap_or(0);
            let mut heard = listened(&mut desk, first);
            if edited.is_some() {
                renamed(&mut desk)?;
            }
            heard.extend(listened(&mut desk, 130 - first));
            Ok(heard)
        };
        let plain = play(None)?;
        assert!(!loud(&plain[at - 200..at]) && loud(&plain[at..at + 200]));
        for block in at / 256 - 4..=at / 256 + 1 {
            let heard = play(Some(block))?;
            let off = plain
                .iter()
                .zip(&heard)
                .position(|(a, b)| (a - b).abs() > 1e-3);
            assert_eq!(off, None, "{held} {block}");
        }
    }
    Ok(())
}
#[test]
fn a_pause_starts_no_click() -> Result<()> {
    let mut dry = Insert::new("space");
    dry.params.insert("mix".into(), 0.);
    // The click waits for another track or for its own plug-in, and is paused
    // well before it, right at it, and less than a fade before it.
    for own in [false, true] {
        for (more, blocks) in [(0, 1), (0, 4), (0, 3), (1, 4)] {
            let mut desk = waiting(200_000, true)?;
            let studio = &mut desk.studio;
            let mut doc = studio.doc.clone().unwrap();
            let i = if own { doc.tracks.len() - 1 } else { 0 };
            doc.tracks[0].inserts.clear();
            doc.tracks[i].inserts.push(dry.clone());
            doc.tracks[i]
                .inserts
                .extend(vec![Insert::new("limiter"); more]);
            studio.refresh(doc, studio.path.clone(), studio.pool.clone())?;
            desk.studio.run(Action::Play)?;
            assert!(!loud(&listened(&mut desk, blocks)));
            desk.studio.run(Action::Pause)?;
            let heard = listened(&mut desk, 40);
            assert!(!loud(&heard), "{own} {more} {blocks}");
        }
    }
    Ok(())
}
#[test]
fn faders_of_a_group_move_within_one_change() -> Result<()> {
    let mut desk = clicked(50_000)?;
    count(&mut desk);
    desk.studio.run(Action::Play)?;
    listened(&mut desk, 2);
    let changes = desk.studio.ears.changes();
    desk.studio.mix();
    assert_eq!(desk.studio.ears.changes(), changes + 2);
    Ok(())
}
#[test]
fn a_click_does_not_keep_generators_going() -> Result<()> {
    let play = |clicks: Option<bool>| -> Result<Vec<f32>> {
        let mut desk = clicked(200_000)?;
        let studio = &mut desk.studio;
        let mut doc = studio.doc.clone().unwrap();
        doc.minimum_frames = Some(20_000);
        for track in &mut doc.tracks {
            track.clips.clear();
        }
        let mut tone = Track::auxiliary("Tone".into());
        tone.inserts = vec![Insert::new("signal")];
        doc.tracks.push(tone);
        if clicks.is_none() {
            let i = doc.tracks.len() - 2;
            doc.tracks[i].inserts.clear();
        }
        studio.refresh(doc, studio.path.clone(), studio.pool.clone())?;
        studio.click.on = clicks == Some(true);
        desk.arm(&[1]);
        desk.record()?;
        let heard = listened(&mut desk, 200);
        desk.studio.run(Action::Cancel)?;
        desk.land();
        Ok(heard)
    };
    let end = 22_000;
    for clicks in [None, Some(false)] {
        let heard = play(clicks)?;
        assert!(loud(&heard[5000..15_000]));
        assert!(!loud(&heard[end..]), "{clicks:?}");
    }
    // Beats alone go on, with silence in between.
    let heard = play(Some(true))?;
    assert!(loud(&heard[end..]));
    let still = |part: &&[f32]| !loud(part);
    assert!(heard[end..].chunks(256).filter(still).count() > 20);
    Ok(())
}
#[test]
fn a_count_off_follows_its_tracks_through_edits() -> Result<()> {
    // What is done to the click after another track moved in ahead of it.
    type Edit = fn(&mut Desk, usize) -> Result<()>;
    let edits: [(&str, bool, Edit); 6] = [
        ("nothing", true, |_, _| Ok(())),
        ("mute", false, |desk, i| {
            desk.studio.doc.as_mut().unwrap().tracks[i].mute = true;
            desk.studio.mix();
            Ok(())
        }),
        ("bypass", false, |desk, i| {
            desk.studio.doc.as_mut().unwrap().tracks[i].inserts[1].bypass = true;
            desk.studio.update_inserts();
            Ok(())
        }),
        ("plug-in removed", false, |desk, i| {
            carried(desk, |doc| {
                doc.tracks[i].inserts.remove(1);
            })
        }),
        ("another kind of pan", false, |desk, i| {
            carried(desk, |doc| doc.tracks[i].pan = None)
        }),
        ("track removed", false, |desk, i| {
            carried(desk, |doc| {
                doc.tracks.remove(i);
            })
        }),
    ];
    for (name, sounds, edit) in edits {
        let mut desk = clicked(50_000)?;
        beside_click(&mut desk, &[Insert::new("eq7")], &[])?;
        count(&mut desk);
        desk.studio.count.bars = 6;
        desk.studio.run(Action::Play)?;
        assert!(loud(&listened(&mut desk, 10)), "{name}");
        carried(&mut desk, |doc| {
            doc.tracks.insert(0, Track::auxiliary("First".into()));
        })?;
        assert!(loud(&listened(&mut desk, 20)), "{name}");
        let i = desk.studio.doc.as_ref().unwrap().tracks.len() - 1;
        edit(&mut desk, i)?;
        listened(&mut desk, 12);
        assert_eq!(loud(&listened(&mut desk, 20)), sounds, "{name}");
        assert!(
            desk.studio
                .playback
                .as_ref()
                .unwrap()
                .ctrl
                .waits
                .load(Relaxed)
                > 0
        );
    }
    Ok(())
}
#[test]
fn a_space_that_is_held_down_plays_or_stops_once() -> Result<()> {
    let mut desk = Desk::new()?;
    desk.rig = Rig::new(4, RATE, 256);
    window::space_once(&desk.ctx);
    // Beside an open clip inspector another line hears it.
    let clips = desk.studio.doc.iter().flat_map(|d| &d.tracks);
    let clip = clips.flat_map(|t| &t.clips).next().unwrap().clone();
    let inspector = || ClipEdit {
        original_bounds: (clip.offset, clip.frames),
        clip: clip.clone(),
        fade_in: 0,
        fade_out: 0,
    };
    for (plays, beside) in [(true, false), (false, false), (true, true), (false, true)] {
        desk.studio.inspector = beside.then(inspector);
        for _ in 0..4 {
            let input = egui::RawInput {
                events: vec![window::space_event()],
                ..Default::default()
            };
            let mut frame = eframe::Frame::_new_kittest();
            let ctx = desk.ctx.clone();
            let _ = ctx.run(input, |ctx| {
                eframe::App::update(&mut desk.studio, ctx, &mut frame)
            });
            let playing = desk.studio.playback.is_some() && !desk.studio.paused;
            assert_eq!(playing, plays);
        }
        // It goes up.
        let up = egui::Event::Key {
            key: egui::Key::Space,
            physical_key: None,
            pressed: false,
            repeat: false,
            modifiers: Default::default(),
        };
        let input = egui::RawInput {
            events: vec![up],
            ..Default::default()
        };
        let _ = desk.ctx.clone().run(input, |_| {});
    }
    Ok(())
}
#[test]
fn a_held_key_presses_a_button_with_the_focus_once() -> Result<()> {
    let mut desk = Desk::new()?;
    window::space_once(&desk.ctx);
    desk.arm(&[1]);
    quick(&mut desk)?;
    desk.step(20);
    let frame = |desk: &mut Desk, event| {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1600., 900.),
            )),
            events: vec![event],
            ..Default::default()
        };
        let mut frame = eframe::Frame::_new_kittest();
        let ctx = desk.ctx.clone();
        let out = ctx.run(input, |ctx| {
            eframe::App::update(&mut desk.studio, ctx, &mut frame)
        });
        let events = out.platform_output.events.into_iter();
        let mut gained = events.filter_map(|e| match e {
            egui::output::OutputEvent::FocusGained(info) => info.label,
            _ => None,
        });
        gained.any(|label| label == "Record")
    };
    let key = |key, pressed| egui::Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: Default::default(),
    };
    let mut found = false;
    for _ in 0..300 {
        found = found || frame(&mut desk, key(egui::Key::Tab, true));
        if found {
            break;
        }
        frame(&mut desk, key(egui::Key::Tab, false));
    }
    assert!(found);
    // The key goes up and down again: it punches in, and then out.
    use egui::Key;
    for (held, punched) in [Key::Space, Key::Enter]
        .map(|k| [(k, true), (k, false)])
        .concat()
    {
        for _ in 0..4 {
            frame(&mut desk, key(held, true));
            let live = desk.studio.tape.live.as_ref().unwrap();
            assert_eq!(live.records_now(), punched);
        }
        frame(&mut desk, key(held, false));
    }
    Ok(())
}
#[test]
fn only_space_stops_repeating_and_each_window_hears_it_once() {
    let ctx = egui::Context::default();
    prepare(&ctx);
    let pressed = |id: egui::ViewportId, key| {
        let mut input = egui::RawInput {
            viewport_id: id,
            events: vec![egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Default::default(),
            }],
            ..Default::default()
        };
        input.viewports.insert(id, Default::default());
        let mut heard = false;
        let _ = ctx.run(input, |ctx| heard = ctx.input(|i| i.key_pressed(key)));
        heard
    };
    let main = egui::ViewportId::ROOT;
    let new = egui::ViewportId::from_hash_of("opened while Space is down");
    use egui::Key;
    assert_eq!(
        [(); 3].map(|_| pressed(main, Key::Space)),
        [true, false, false]
    );
    assert_eq!(
        [(); 3].map(|_| pressed(new, Key::Space)),
        [true, false, false]
    );
    for key in [
        Key::ArrowLeft,
        Key::ArrowUp,
        Key::Comma,
        Key::Period,
        Key::T,
        Key::Enter,
    ] {
        assert_eq!([(); 3].map(|_| pressed(main, key)), [true; 3]);
    }
}
#[test]
fn a_held_enter_goes_on_in_a_field_with_lines() {
    let ctx = egui::Context::default();
    prepare(&ctx);
    let mut text = String::new();
    let mut frame = |events| {
        let input = egui::RawInput {
            events,
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.text_edit_multiline(&mut text).request_focus();
            });
        });
        text.len()
    };
    frame(vec![]);
    frame(vec![]);
    let key = |key, pressed| egui::Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: Default::default(),
    };
    use egui::Key::{Enter, Tab};
    let held = || vec![key(Enter, true)];
    assert_eq!([(); 4].map(|_| frame(held())), [1, 2, 3, 4]);
    // Tab ends this hold, not the next one.
    frame(vec![key(Tab, true)]);
    assert_eq!([(); 2].map(|_| frame(held())), [4, 4]);
    frame(vec![key(Enter, false)]);
    assert_eq!([(); 3].map(|_| frame(held())), [5, 6, 7]);
    // The end of one hold and the start of the next in the same frame.
    frame(vec![key(Tab, true)]);
    let both = vec![key(Enter, true), key(Enter, false), key(Enter, true)];
    assert_eq!(frame(both), 8);
    assert_eq!(frame(held()), 9);
}
#[test]
fn a_held_enter_presses_no_button_that_the_focus_moves_to() {
    use egui::{Key, Modifiers};
    #[derive(Clone, Copy, PartialEq, Debug)]
    enum From {
        Nothing,
        Field,
        Last,
    }
    for from in [From::Nothing, From::Field, From::Last] {
        for modifiers in [Modifiers::NONE, Modifiers::SHIFT] {
            for tab_first in [true, false] {
                let ctx = egui::Context::default();
                prepare(&ctx);
                let (mut text, mut clicks) = (String::new(), 0);
                let mut frame = |events, focus: Option<From>| {
                    let input = egui::RawInput {
                        events,
                        ..Default::default()
                    };
                    let _ = ctx.run(input, |ctx| {
                        egui::CentralPanel::default().show(ctx, |ui| {
                            clicks += ui.button("First").clicked() as u32;
                            let field = ui.text_edit_multiline(&mut text);
                            let last = ui.button("Last");
                            clicks += last.clicked() as u32;
                            match focus {
                                Some(From::Field) => field.request_focus(),
                                Some(From::Last) => last.request_focus(),
                                _ => {}
                            }
                        });
                    });
                    clicks
                };
                let key = |key, pressed, modifiers| egui::Event::Key {
                    key,
                    physical_key: None,
                    pressed,
                    repeat: false,
                    modifiers,
                };
                let enter = || key(Key::Enter, true, Modifiers::NONE);
                frame(vec![], Some(from));
                frame(vec![], None);
                // Only a button that has the focus hears it go down.
                let own = (from == From::Last) as u32;
                assert_eq!(frame(vec![enter()], None), own);
                let mut both = vec![key(Key::Tab, true, modifiers), enter()];
                if !tab_first {
                    both.reverse();
                }
                let case = (from, modifiers, tab_first);
                assert_eq!(frame(both, None), own, "{case:?}");
                for _ in 0..3 {
                    assert_eq!(frame(vec![enter()], None), own, "{case:?}");
                }
                // The button that got the focus is pressed when it goes down anew.
                let to_field = from == From::Last && modifiers.shift;
                frame(vec![key(Key::Enter, false, Modifiers::NONE)], None);
                let pressed = own + !to_field as u32;
                assert_eq!(frame(vec![enter()], None), pressed, "{case:?}");
                assert_eq!(frame(vec![enter()], None), pressed, "{case:?}");
            }
        }
    }
}

fn played(bytes: &[u8]) -> brotools_surface::keys::Message {
    brotools_surface::keys::Message::new("Keys", Instant::now(), bytes).unwrap()
}
/// Record and Play with Wait for Note on.
fn waits(desk: &mut Desk, mode: Mode) -> Result<()> {
    desk.studio.inputs.pretend("Keys");
    desk.studio.tape.mode = mode;
    if !desk.studio.tape.wait.on {
        desk.studio.run(Action::Wait)?;
    }
    desk.rig = Rig::new(4, RATE, 256);
    desk.studio.press_record()?;
    desk.studio.run(Action::Play)
}
#[test]
fn a_take_begins_with_the_first_note() -> Result<()> {
    let mut desk = Desk::new()?;
    desk.arm(&[1]);
    desk.studio.cursor = 9000;
    waits(&mut desk, Mode::default())?;
    // Pre-roll would keep whoever has begun to play waiting.
    (desk.studio.rolls.amounts, desk.studio.rolls.on) = ([4000, 0], [true; 2]);
    desk.step(20);
    assert!(desk.studio.waiting() && desk.studio.tape.live.is_none());
    assert_eq!(desk.studio.transport_status, wait::TOLD);
    // Letting go of something is no beginning.
    for bytes in [
        [0x80, 60, 64],
        [0x90, 60, 0],
        [0xb0, 64, 0],
        [0xb3, 66, 63],
        [0xb0, 67, 0],
    ] {
        assert!(!desk.studio.follow_wait(&desk.ctx, &[played(&bytes)]));
        assert!(desk.studio.waiting(), "{bytes:?}");
    }
    // The first of two begins it, whichever is read first.
    let (early, late) = (played(&[0x90, 60, 80]), played(&[0x90, 64, 80]));
    let both = [late, early.clone()];
    assert_eq!(wait::first(&both, early.at), Some(early.at));
    // One that came too soon does not hide the next.
    assert_eq!(wait::first(&both, both[0].at), Some(both[0].at));
    assert!(desk.studio.follow_wait(&desk.ctx, &both));
    assert!(!desk.studio.waiting() && !desk.studio.tape.ready);
    assert_eq!(desk.studio.tape.live.as_ref().unwrap().at, 9000);
    // It is of this take alone.
    assert!(desk.studio.tape.wait.first.is_none());
    desk.step(80);
    desk.studio.run(Action::Stop)?;
    desk.land();
    assert_eq!(desk.clips(1)[0].start, 9000);
    Ok(())
}
#[test]
fn anything_that_is_played_ends_the_wait() -> Result<()> {
    for bytes in [
        &[0xa0, 60, 5][..],
        &[0xb0, 1, 0],
        &[0xb0, 64, 127],
        &[0xc0, 5],
        &[0xd0, 9],
        &[0xe0, 0, 64],
    ] {
        let mut desk = Desk::new()?;
        desk.arm(&[1]);
        waits(&mut desk, Mode::default())?;
        assert!(desk.studio.follow_wait(&desk.ctx, &[played(bytes)]));
        assert!(desk.studio.tape.live.is_some(), "{bytes:?}");
        desk.studio.run(Action::Cancel)?;
        desk.land();
    }
    Ok(())
}
#[test]
fn a_wait_can_be_given_up() -> Result<()> {
    let mut desk = Desk::new()?;
    desk.arm(&[1]);
    for give_up in [
        Action::Stop,
        Action::Play,
        Action::Record,
        Action::Cancel,
        Action::Wait,
    ] {
        waits(&mut desk, Mode::default())?;
        desk.studio.cursor = 9000;
        assert!(desk.studio.waiting());
        let lost = played(&[0x90, 60, 80]);
        desk.studio.run(give_up)?;
        assert_eq!(desk.studio.cursor, 9000);
        assert!(!desk.studio.waiting());
        // What was played in the wait can arrive after it.
        assert_eq!(desk.studio.part_played(vec![lost]), [vec![], vec![]]);
        let note = [played(&[0x90, 60, 80])];
        // The note is for Step Input again.
        let [first, rest] = desk.studio.part_played(note.to_vec());
        assert!(first.is_empty() && rest.len() == 1);
        assert!(!desk.studio.follow_wait(&desk.ctx, &note));
        assert_eq!(desk.studio.transport_status, "Stopped");
        assert!(desk.studio.tape.live.is_none());
    }
    // Stop in the transport only lets Record go. Record right after it, in
    // the same frame, waits for Play.
    waits(&mut desk, Mode::default())?;
    desk.studio.tape.ready = false;
    desk.studio.press_record()?;
    assert!(!desk.studio.waiting());
    assert_eq!(desk.studio.transport_status, "Stopped");
    assert!(
        !desk
            .studio
            .follow_wait(&desk.ctx, &[played(&[0x90, 60, 80])])
    );
    assert!(desk.studio.tape.ready && desk.studio.tape.live.is_none());
    Ok(())
}
#[test]
fn a_wait_says_at_once_what_is_missing() -> Result<()> {
    let mut desk = Desk::new()?;
    desk.studio.tape.wait.on = true;
    let told = |desk: &mut Desk| desk.studio.record().unwrap_err().to_string();
    assert!(
        told(&mut desk).contains("record-enable"),
        "{}",
        told(&mut desk)
    );
    desk.arm(&[1]);
    assert!(told(&mut desk).contains("MIDI input"));
    assert!(!desk.studio.waiting());
    // A track disarmed since is told when the note comes.
    waits(&mut desk, Mode::default())?;
    desk.arm(&[1]);
    desk.studio
        .follow_wait(&desk.ctx, &[played(&[0x90, 60, 80])]);
    assert!(desk.studio.status.starts_with("Error"));
    assert!(!desk.studio.waiting() && !desk.studio.tape.ready);
    assert!(desk.studio.tape.live.is_none());
    Ok(())
}
#[test]
fn a_dialog_holds_the_wait() -> Result<()> {
    let mut desk = Desk::new()?;
    desk.arm(&[1]);
    waits(&mut desk, Mode::default())?;
    let note = [played(&[0x90, 60, 80])];
    desk.studio.setup_open = true;
    assert!(!desk.studio.follow_wait(&desk.ctx, &note));
    desk.studio.setup_open = false;
    // One that holds only its own window.
    desk.studio.setup.pretend(true);
    assert!(!desk.studio.follow_wait(&desk.ctx, &note));
    desk.studio.setup.pretend(false);
    desk.studio.editors.spot = Some(midi_edit::Spot::pretend());
    assert!(!desk.studio.follow_wait(&desk.ctx, &note));
    desk.studio.editors.spot = None;
    desk.studio.rack.pretend();
    assert!(!desk.studio.follow_wait(&desk.ctx, &note));
    desk.studio.rack = Default::default();
    // What was played before the last of them closed is not for the wait.
    assert!(!desk.studio.follow_wait(&desk.ctx, &note));
    assert!(desk.studio.waiting() && desk.studio.tape.live.is_none());
    desk.studio
        .follow_wait(&desk.ctx, &[played(&[0x90, 60, 80])]);
    assert!(desk.studio.tape.live.is_some());
    desk.studio.run(Action::Cancel)?;
    desk.land();
    Ok(())
}
#[test]
fn a_pass_waits_too_and_only_records_if_record_was_pressed() -> Result<()> {
    for pressed in [false, true] {
        let mut desk = Desk::new()?;
        desk.arm(&[1]);
        desk.studio.inputs.pretend("Keys");
        desk.studio.tape.wait.on = true;
        if pressed {
            desk.studio.press_record()?;
        }
        quick(&mut desk)?;
        assert!(desk.studio.waiting());
        desk.studio
            .follow_wait(&desk.ctx, &[played(&[0x90, 60, 80])]);
        desk.step(80);
        let live = desk.studio.tape.live.as_ref().unwrap();
        assert_eq!(live.records_now(), pressed);
        desk.studio.run(Action::Stop)?;
        desk.land();
        assert_eq!(desk.clips(1).len(), usize::from(pressed));
    }
    Ok(())
}
#[test]
fn only_one_of_count_off_and_wait_for_note_is_on() {
    let mut studio = Studio::default();
    studio.count.on = true;
    studio.turn_wait();
    assert!(studio.tape.wait.on && !studio.count.on);
    studio.turn_count();
    assert!(!studio.tape.wait.on && studio.count.on);
    studio.turn_count();
    assert!(!studio.tape.wait.on && !studio.count.on);
}
#[test]
fn a_wait_ends_when_what_it_was_for_changes() -> Result<()> {
    let note = [played(&[0x90, 60, 80])];
    let quits: [fn(&mut Studio) -> Result<()>; 5] = [
        |s| {
            s.tape.mode = Mode::Normal;
            Ok(())
        },
        |s| {
            s.tape.mode = Mode::Loop;
            Ok(())
        },
        |s| {
            s.inputs.unplug();
            Ok(())
        },
        |s| s.run(Action::Open(s.path.clone())),
        |s| s.revert(),
    ];
    for (n, quit) in quits.into_iter().enumerate() {
        let mut desk = Desk::new()?;
        desk.arm(&[1]);
        desk.studio.inputs.pretend("Keys");
        desk.studio.tape.wait.on = true;
        // Play alone, so nothing at all may be recorded.
        quick(&mut desk)?;
        assert!(desk.studio.waiting());
        quit(&mut desk.studio)?;
        assert!(!desk.studio.follow_wait(&desk.ctx, &note), "{n}");
        assert!(!desk.studio.waiting() && !desk.studio.tape.ready, "{n}");
        assert!(desk.studio.tape.live.is_none(), "{n}");
        assert_ne!(desk.studio.transport_status, wait::TOLD);
        assert_eq!(desk.studio.status.contains("no MIDI input"), n == 2);
    }
    Ok(())
}
#[test]
fn what_was_played_before_the_wait_is_not_for_it() -> Result<()> {
    let mut desk = Desk::new()?;
    desk.arm(&[1]);
    let old = played(&[0x90, 60, 80]);
    let up = played(&[0x80, 60, 64]);
    // This one is still down.
    let down = played(&[0x90, 62, 80]);
    waits(&mut desk, Mode::default())?;
    assert!(
        !desk
            .studio
            .follow_wait(&desk.ctx, std::slice::from_ref(&old))
    );
    assert!(desk.studio.waiting());
    let new = played(&[0x90, 64, 80]);
    let before = vec![old.clone(), up.clone(), down];
    let all = [&before[..], std::slice::from_ref(&new)].concat();
    let parts = desk.studio.part_played(all);
    assert_eq!(parts, [vec![new], before]);
    // Another wait right after it, and one key that goes up in between.
    let lost = played(&[0x80, 62, 64]);
    desk.studio.run(Action::Stop)?;
    let between = [played(&[0x90, 65, 80]), played(&[0x80, 65, 64])];
    waits(&mut desk, Mode::default())?;
    let new = played(&[0x90, 66, 80]);
    let mut all = vec![old.clone(), up.clone(), lost];
    all.extend(between.clone());
    all.push(new.clone());
    let [first, rest] = desk.studio.part_played(all);
    assert_eq!(first, [new]);
    assert_eq!(rest, [&[old, up][..], &between].concat());
    desk.studio.run(Action::Stop)?;
    // The window stood still until long after a wait that was given up.
    waits(&mut desk, Mode::default())?;
    let late = [played(&[0x90, 68, 80]), played(&[0x80, 68, 64])];
    desk.studio.run(Action::Stop)?;
    std::thread::sleep(Duration::from_millis(1100));
    let next = played(&[0x90, 69, 80]);
    let all = [&late[..], std::slice::from_ref(&next)].concat();
    assert_eq!(desk.studio.part_played(all), [vec![], vec![next]]);
    // Whatever is struck after it is whole again, even if it is still down.
    let after = played(&[0x90, 67, 80]);
    let parts = desk.studio.part_played(vec![after.clone()]);
    assert_eq!(parts, [vec![], vec![after]]);
    Ok(())
}
/// One frame of the whole window, with a note that arrives as it begins.
fn frame(desk: &mut Desk, keys: &[(egui::Modifiers, egui::Key)], close: bool) {
    desk.studio.inputs.fake = vec![played(&[0x90, 60, 80])];
    let mut input = egui::RawInput::default();
    for (modifiers, key) in keys.iter().copied() {
        input.modifiers = modifiers;
        input.events.push(egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        });
    }
    if close {
        let root = input.viewports.entry(egui::ViewportId::ROOT).or_default();
        root.events.push(egui::ViewportEvent::Close);
    }
    let mut frame = eframe::Frame::_new_kittest();
    let ctx = desk.ctx.clone();
    let _ = ctx.run(input, |ctx| {
        eframe::App::update(&mut desk.studio, ctx, &mut frame)
    });
}
#[test]
fn a_note_behind_a_dialog_is_not_for_the_wait() -> Result<()> {
    for picker in [false, true] {
        let mut desk = Desk::new()?;
        desk.arm(&[1]);
        waits(&mut desk, Mode::default())?;
        if picker {
            // The system's own dialog stops the window, so the note is heard
            // in the frame after it.
            picker::pretend();
            let note = played(&[0x90, 60, 80]);
            assert!(!desk.studio.follow_wait(&desk.ctx, &[]));
            assert!(!desk.studio.follow_wait(&desk.ctx, &[note]));
        } else {
            desk.studio.open_count();
            frame(&mut desk, &[(Default::default(), egui::Key::Escape)], false);
            assert!(desk.studio.dialog.is_none());
        }
        assert!(desk.studio.waiting() && desk.studio.tape.live.is_none());
        frame(&mut desk, &[], false);
        assert!(desk.studio.tape.live.is_some());
        desk.studio.run(Action::Cancel)?;
        desk.land();
    }
    Ok(())
}
/// One pass of a window that shows a dialog the session knows nothing of.
fn strange(desk: &Desk, id: egui::ViewportId, open: bool) {
    let mut input = egui::RawInput {
        viewport_id: id,
        ..Default::default()
    };
    input.viewports.insert(id, Default::default());
    let _ = desk.ctx.run(input, |ctx| {
        if open {
            egui::Modal::new("a new dialog".into()).show(ctx, |ui| ui.label("?"));
        }
    });
}
#[test]
fn any_dialog_holds_the_wait_in_any_window() -> Result<()> {
    let other = egui::ViewportId::from_hash_of("another window");
    for id in [egui::ViewportId::ROOT, other] {
        let mut desk = Desk::new()?;
        prepare(&desk.ctx);
        desk.arm(&[1]);
        waits(&mut desk, Mode::default())?;
        for _ in 0..3 {
            strange(&desk, id, true);
            // The window that shows it is drawn along with the main one.
            strange(&desk, other, id == other);
            frame(&mut desk, &[], false);
            assert!(!desk.studio.asked());
            assert!(desk.studio.waiting() && desk.studio.tape.live.is_none());
        }
        if id == other {
            // It has closed, which its window tells in its next pass.
            strange(&desk, id, false);
            frame(&mut desk, &[], false);
            assert!(desk.studio.waiting() && desk.studio.tape.live.is_none());
        }
        frame(&mut desk, &[], false);
        assert!(desk.studio.tape.live.is_some());
        desk.studio.run(Action::Cancel)?;
        desk.land();
    }
    Ok(())
}
#[test]
fn a_question_of_the_system_holds_the_wait() -> Result<()> {
    use rfd::MessageDialogResult::{Cancel, No, Yes};
    let folder = PathBuf::from("Elsewhere");
    for (answer, picked, again) in [
        (Yes, None, true),
        (No, Some(folder.clone()), true),
        (No, None, false),
        (Cancel, None, false),
    ] {
        let mut desk = Desk::new()?;
        desk.arm(&[1]);
        waits(&mut desk, Mode::default())?;
        picker::ANSWER.set(Some(answer.clone()));
        assert_eq!(ask_split_aaf(), answer == Yes);
        picker::ANSWER.set(Some(answer.clone()));
        picker::FOLDER.set(Some(picked.clone()));
        let mut choices = brotools_session_import::Choices::default();
        assert_eq!(ask_takes("Some are missing", &mut choices), again);
        assert_eq!(choices.main_only, answer == Yes);
        assert_eq!(choices.audio, picked);
        picker::FOLDER.take();
        let note = [played(&[0x90, 60, 80])];
        // Nothing else asks for a frame here.
        let quiet = egui::Context::default();
        for _ in 0..4 {
            let _ = quiet.run(Default::default(), |_| ());
        }
        assert!(!quiet.has_requested_repaint());
        assert!(!desk.studio.follow_wait(&quiet, &note));
        assert!(desk.studio.waiting());
        // Or the next note would only tell that the dialog has closed.
        assert!(quiet.has_requested_repaint());
        assert!(
            desk.studio
                .follow_wait(&desk.ctx, &[played(&[0x90, 60, 80])])
        );
        desk.studio.run(Action::Cancel)?;
        desk.land();
    }
    Ok(())
}
#[test]
fn an_open_dialog_does_not_redraw_the_window_all_the_time() -> Result<()> {
    let mut desk = Desk::new()?;
    desk.arm(&[1]);
    waits(&mut desk, Mode::default())?;
    let quiet = egui::Context::default();
    prepare(&quiet);
    let mut delays = vec![];
    for n in 0..30 {
        let input = egui::RawInput {
            time: Some(f64::from(n)),
            ..Default::default()
        };
        let out = quiet.run(input, |ctx| {
            if n < 20 {
                egui::Modal::new("a new dialog".into()).show(ctx, |ui| ui.label("?"));
            }
            assert!(!desk.studio.follow_wait(ctx, &[]));
        });
        delays.push(out.viewport_output[&egui::ViewportId::ROOT].repaint_delay);
    }
    // It looks again from time to time, and not at all once it is free.
    let some = Duration::from_millis(100)..Duration::from_secs(1);
    assert!(
        delays[10..20].iter().all(|d| some.contains(d)),
        "{delays:?}"
    );
    assert!(delays[25..].iter().all(|d| *d > some.end), "{delays:?}");
    assert!(desk.studio.waiting());
    Ok(())
}
#[test]
fn a_track_that_is_made_ready_during_the_wait_is_not_in_the_pass() -> Result<()> {
    use arm::{Press, Reach};
    let mut desk = Desk::new()?;
    desk.arm(&[1]);
    waits(&mut desk, Mode::Track)?;
    let ready = desk.studio.arm.punchable();
    assert_eq!(ready, [1].into());
    for how in [Press::Record, Press::Punch] {
        for reach in [Reach::One, Reach::Every] {
            desk.studio.status.clear();
            desk.studio.arm(0, how(reach));
            assert!(desk.studio.status.contains("before Play"));
            assert!(desk.studio.arm.punchable().is_subset(&ready));
            assert!(!desk.studio.arm.has(0));
        }
    }
    assert!(desk.studio.waiting());
    if !desk.studio.arm.has(1) {
        desk.studio.arm(1, Press::Record(Reach::One));
    }
    assert_eq!(desk.studio.arm.punchable(), ready);
    assert!(
        desk.studio
            .follow_wait(&desk.ctx, &[played(&[0x90, 60, 80])])
    );
    let live = desk.studio.tape.live.as_ref().unwrap();
    assert!(live.lanes.iter().all(|l| l.track == 1));
    desk.studio.run(Action::Cancel)?;
    desk.land();
    // Without a wait it can be made ready as before.
    desk.studio.arm(0, Press::Punch(Reach::One));
    assert!(desk.studio.arm.punchable().contains(&0));
    Ok(())
}
#[test]
fn a_wait_does_not_follow_into_another_project() -> Result<()> {
    for saved in [false, true] {
        let mut desk = Desk::new()?;
        desk.arm(&[1]);
        waits(&mut desk, Mode::default())?;
        let away = desk.dir.path().join("Away");
        std::fs::create_dir(&away)?;
        let path = away.join("Other.brotools");
        picker::FOLDER.set(Some(saved.then(|| path.clone())));
        desk.studio.run(Action::Save(true))?;
        assert_eq!(desk.studio.path == path, saved);
        // The question itself holds back the first frame.
        frame(&mut desk, &[], false);
        assert_eq!(desk.studio.waiting(), !saved);
        frame(&mut desk, &[], false);
        assert_eq!(desk.studio.tape.live.is_some(), !saved);
        assert!(!saved || !desk.studio.tape.ready);
        assert_eq!(desk.studio.transport_status == "Stopped", saved);
        desk.studio.run(Action::Cancel)?;
        desk.land();
    }
    Ok(())
}
/// Every window of its own hears these keys, along with a note.
#[test]
fn a_wait_and_its_take_end_with_the_keys_of_any_window() -> Result<()> {
    use egui::{Key, Modifiers, ViewportId};
    type Keys = Rc<RefCell<Option<(ViewportId, Modifiers, Key)>>>;
    let keys = Keys::default();
    let sent = keys.clone();
    egui::Context::set_immediate_viewport_renderer(move |ctx, window| {
        let id = window.ids.this;
        let mut input = egui::RawInput {
            viewport_id: id,
            ..Default::default()
        };
        if let Some((_, modifiers, key)) = sent.borrow_mut().take_if(|k| k.0 == id) {
            input.modifiers = modifiers;
            // One that never goes up would only repeat itself.
            for pressed in [true, false] {
                input.events.push(egui::Event::Key {
                    key,
                    physical_key: None,
                    pressed,
                    repeat: false,
                    modifiers,
                });
            }
        }
        input.viewports.insert(id, Default::default());
        let mut show = Some(window.viewport_ui_cb);
        let _ = ctx.run(input, |ctx| {
            if let Some(mut show) = show.take() {
                show(ctx);
            }
        });
    });
    let editor = ViewportId::from_hash_of(("midi editor", 7u64));
    for own in 0..2 {
        for (modifiers, key) in [
            (Modifiers::COMMAND, Key::Period),
            (Modifiers::NONE, Key::F11),
            (Modifiers::NONE, Key::F12),
            (Modifiers::NONE, Key::Space),
        ] {
            let mut desk = Desk::new()?;
            desk.ctx.set_embed_viewports(false);
            desk.arm(&[1]);
            let id = if own == 0 {
                let ed = midi_editor::Editor::new(7, 1);
                desk.studio.editors.open.push(ed);
                editor
            } else {
                desk.studio
                    .open_audiosuite(brotools_engine::plugins::spec("trim").unwrap());
                ViewportId::from_hash_of(("audiosuite", 0u64))
            };
            waits(&mut desk, Mode::default())?;
            *keys.borrow_mut() = Some((id, modifiers, key));
            frame(&mut desk, &[], false);
            assert!(keys.borrow().is_none(), "{own} {key:?} was not heard");
            assert!(!desk.studio.waiting() && !desk.studio.tape.ready);
            assert!(desk.studio.tape.live.is_none(), "{own} {key:?}");
            assert_eq!(desk.studio.tape.wait.on, key != Key::F11);
            // Behind a dialog only Cancel ends the wait.
            waits(&mut desk, Mode::default())?;
            desk.studio.open_count();
            *keys.borrow_mut() = Some((id, modifiers, key));
            frame(&mut desk, &[], false);
            assert!(desk.studio.asked() && keys.borrow().is_none());
            assert_eq!(desk.studio.waiting(), key != Key::Period);
            frame(&mut desk, &[(Default::default(), Key::Escape)], false);
            desk.studio.run(Action::Cancel)?;
            assert!(!desk.studio.asked() && desk.studio.tape.live.is_none());
            // Nor does anything begin behind one that leaves the session free.
            for waiting in [true, false] {
                if waiting {
                    waits(&mut desk, Mode::default())?;
                } else {
                    desk.studio.tape.wait.on = false;
                    desk.studio.tape.ready = true;
                }
                for window in [id, ViewportId::ROOT] {
                    // One that no window draws stays as it is.
                    let mut spot = midi_edit::Spot::pretend();
                    spot.owner = Some(99);
                    desk.studio.editors.spot = Some(spot);
                    desk.studio.status.clear();
                    let root = [(modifiers, key)];
                    let root = if window == id { &[][..] } else { &root };
                    *keys.borrow_mut() = (window == id).then_some((id, modifiers, key));
                    frame(&mut desk, root, false);
                    let up = egui::Event::Key {
                        key,
                        physical_key: None,
                        pressed: false,
                        repeat: false,
                        modifiers,
                    };
                    let input = egui::RawInput {
                        events: vec![up],
                        ..Default::default()
                    };
                    let _ = desk.ctx.clone().run(input, |_| {});
                    assert!(keys.borrow().is_none() && desk.studio.tape.live.is_none());
                    let ends = key == Key::Period;
                    assert_eq!(desk.studio.waiting(), waiting && !ends);
                    // Beside its own dialog the editor leaves Space alone.
                    let still = window == editor && key == Key::Space;
                    let told = desk.studio.status.contains("close the dialog");
                    assert_eq!(told, !ends && !still, "{own} {key:?} {waiting}");
                    assert_eq!(desk.studio.tape.wait.on, waiting);
                    if waiting && ends {
                        // Nor can another wait begin behind it.
                        assert!(desk.studio.begin_wait(true).is_err());
                        assert!(!desk.studio.waiting());
                        desk.studio.editors.spot = None;
                        waits(&mut desk, Mode::default())?;
                    }
                }
                desk.studio.editors.spot = None;
                desk.studio.run(Action::Cancel)?;
                desk.studio.tape.ready = false;
            }
            // The take that a note has begun hears them too.
            if key == Key::F11 {
                continue;
            }
            waits(&mut desk, Mode::default())?;
            frame(&mut desk, &[], false);
            assert!(desk.studio.tape.live.is_some());
            desk.step(40);
            *keys.borrow_mut() = Some((id, modifiers, key));
            frame(&mut desk, &[], false);
            desk.land();
            assert!(desk.studio.tape.live.is_none());
            // Only Cancel does not keep it.
            assert_eq!(desk.clips(1).len(), usize::from(key != Key::Period));
        }
    }
    Ok(())
}
#[test]
fn a_note_counts_while_the_wait_still_looks_for_free_names() -> Result<()> {
    let mut desk = Desk::new()?;
    desk.arm(&[1]);
    waits(&mut desk, Mode::default())?;
    desk.studio.run(Action::Stop)?;
    let doc = desk.studio.doc.clone().unwrap();
    let name = desk.studio.armed(&doc)?[0].path.clone();
    let folder = name.parent().unwrap();
    let file = name.file_name().unwrap().to_str().unwrap();
    assert!(file.contains("_01"), "{file}");
    for n in 1..5000 {
        let taken = file.replace("_01", &format!("_{n:02}"));
        std::fs::write(folder.join(taken), "")?;
    }
    desk.studio.press_record()?;
    let from = Instant::now();
    desk.studio.run(Action::Play)?;
    let note =
        brotools_surface::keys::Message::new("Keys", from + from.elapsed() / 2, &[0x90, 60, 80]);
    let [first, rest] = desk.studio.part_played(vec![note.unwrap()]);
    assert_eq!((first.len(), rest.len()), (1, 0));
    assert!(desk.studio.follow_wait(&desk.ctx, &first));
    desk.studio.run(Action::Cancel)?;
    desk.land();
    Ok(())
}
#[test]
fn a_wait_ends_when_the_place_to_record_changes() -> Result<()> {
    type Change = fn(&mut Studio) -> Result<()>;
    let changes: [(&str, bool, Change); 5] = [
        ("nothing", true, |_| Ok(())),
        ("a click track", false, |s| {
            let doc = s.doc.clone().unwrap();
            let mut next = doc.clone();
            next.tracks.push(Track::auxiliary("Click".into()));
            s.refresh(next, s.path.clone(), s.pool.clone())
        }),
        ("another range", false, |s| {
            s.span = Some(tools::Span::over(1..=1, &(9000..12_000)));
            Ok(())
        }),
        ("no range", false, |s| {
            s.span = None;
            Ok(())
        }),
        ("the cursor", false, |s| {
            s.cursor += 1;
            Ok(())
        }),
    ];
    for ranged in [true, false] {
        for (name, stays, change) in &changes {
            let mut desk = Desk::new()?;
            desk.arm(&[1]);
            desk.studio.cursor = 9000;
            desk.studio.span = ranged.then(|| tools::Span::over(1..=1, &(9000..30_000)));
            waits(&mut desk, Mode::default())?;
            let before = desk.studio.place();
            change(&mut desk.studio)?;
            // The cursor counts only without a range, and the other way round.
            let same = before == desk.studio.place();
            assert!(same || !stays, "{name}");
            let begun = desk
                .studio
                .follow_wait(&desk.ctx, &[played(&[0x90, 60, 80])]);
            assert_eq!(begun, same, "{name} {ranged}");
            assert_eq!(desk.studio.tape.live.is_some(), same, "{name} {ranged}");
            assert_eq!(desk.studio.status.contains("has changed"), !same);
            assert!(!desk.studio.waiting() && !desk.studio.tape.ready);
            if ranged && ["a click track", "another range", "no range"].contains(name) {
                assert!(!same, "{name}");
            }
            if !same {
                continue;
            }
            desk.step(200);
            desk.studio.run(Action::Stop)?;
            desk.land();
            let clip = &desk.clips(1)[0];
            assert_eq!(clip.start, 9000);
            assert_eq!(clip.frames == 21_000, ranged, "{name}");
        }
    }
    Ok(())
}
#[test]
fn every_dialog_of_the_system_is_noted() -> Result<()> {
    let mut folders = vec![Path::new(env!("CARGO_MANIFEST_DIR")).join("src")];
    let mut seen = 0;
    while let Some(folder) = folders.pop() {
        for file in std::fs::read_dir(folder)? {
            let path = file?.path();
            if path.is_dir() {
                // The programs show theirs before there is a window.
                if !path.ends_with("bin") {
                    folders.push(path);
                }
                continue;
            }
            if path.ends_with("picker.rs") || path.ends_with("live_tests.rs") {
                continue;
            }
            seen += 1;
            let text = std::fs::read_to_string(&path)?;
            for own in [
                "rfd::FileDialog",
                "rfd::MessageDialog::",
                "rfd::Async",
                "use rfd",
            ] {
                assert!(!text.contains(own), "{own} in {}", path.display());
            }
        }
    }
    assert!(seen > 40);
    Ok(())
}
#[test]
fn a_note_behind_a_render_is_not_for_the_wait() -> Result<()> {
    let mut desk = Desk::new()?;
    desk.arm(&[1]);
    waits(&mut desk, Mode::default())?;
    // Its window is still there as the frame begins that ends it.
    desk.studio.pretend_render();
    frame(&mut desk, &[], false);
    assert!(!desk.studio.asked());
    assert!(desk.studio.waiting() && desk.studio.tape.live.is_none());
    frame(&mut desk, &[], false);
    assert!(desk.studio.tape.live.is_some());
    desk.studio.run(Action::Cancel)?;
    desk.land();
    Ok(())
}
#[test]
fn a_space_that_is_held_down_gives_up_a_pass_once() -> Result<()> {
    for mode in [Mode::Quick, Mode::Track] {
        let mut desk = Desk::new()?;
        window::space_once(&desk.ctx);
        desk.arm(&[1]);
        if mode == Mode::Track {
            desk.studio.arm(1, arm::Press::Punch(arm::Reach::One));
        }
        desk.studio.inputs.pretend("Keys");
        desk.studio.tape.wait.on = true;
        desk.studio.tape.mode = mode;
        desk.rig = Rig::new(4, RATE, 256);
        desk.studio.run(Action::Play)?;
        assert!(desk.studio.waiting());
        let space = (Default::default(), egui::Key::Space);
        // egui itself tells which ones repeat.
        for _ in 0..3 {
            frame(&mut desk, &[space], false);
            assert!(!desk.studio.waiting() && desk.studio.tape.live.is_none());
            assert!(desk.studio.playback.is_none());
        }
    }
    Ok(())
}
#[test]
fn leaving_comes_before_the_note() -> Result<()> {
    let all = egui::Modifiers::COMMAND;
    let quit = (all, egui::Key::Q);
    let cancel = (all, egui::Key::Period);
    for (keys, close, dirty) in [
        (&[][..], true, false),
        (&[], true, true),
        (&[quit], false, false),
        (&[cancel], false, false),
    ] {
        let mut desk = Desk::new()?;
        desk.arm(&[1]);
        if dirty {
            desk.studio.selection = Some((0, 0));
            desk.studio.run(Action::ToggleClipMute)?;
        }
        assert_eq!(desk.studio.dirty(), dirty);
        waits(&mut desk, Mode::default())?;
        frame(&mut desk, keys, close);
        assert!(!desk.studio.waiting() && !desk.studio.tape.ready);
        assert!(desk.studio.tape.live.is_none(), "{keys:?} {close}");
        frame(&mut desk, &[], false);
        assert!(desk.studio.tape.live.is_none(), "{keys:?} {close}");
    }
    Ok(())
}
#[test]
fn the_options_of_count_off_do_not_turn_it_back_on() -> Result<()> {
    let mut desk = Desk::new()?;
    desk.studio.count.on = true;
    desk.studio.open_count();
    if let Some(dialogs::Dialog::Count(count, _)) = &mut desk.studio.dialog {
        count.bars = 5;
    }
    // The transport has a window of its own.
    desk.studio.turn_wait();
    frame(&mut desk, &[(Default::default(), egui::Key::Enter)], false);
    assert!(desk.studio.dialog.is_none());
    assert_eq!(desk.studio.count.bars, 5);
    assert!(desk.studio.tape.wait.on && !desk.studio.count.on);
    Ok(())
}
#[test]
fn a_stop_in_the_same_frame_comes_before_the_note() -> Result<()> {
    for stopped in [true, false] {
        let mut desk = Desk::new()?;
        desk.arm(&[1]);
        waits(&mut desk, Mode::default())?;
        desk.studio.inputs.fake = vec![played(&[0x90, 60, 80])];
        let space = egui::Event::Key {
            key: egui::Key::Space,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        };
        let input = egui::RawInput {
            events: stopped.then_some(space).into_iter().collect(),
            ..Default::default()
        };
        let mut frame = eframe::Frame::_new_kittest();
        let ctx = desk.ctx.clone();
        let _ = ctx.run(input, |ctx| {
            eframe::App::update(&mut desk.studio, ctx, &mut frame)
        });
        assert_eq!(desk.studio.tape.live.is_some(), !stopped);
        assert!(!desk.studio.waiting());
        if !stopped {
            desk.studio.run(Action::Cancel)?;
            desk.land();
        }
    }
    Ok(())
}
#[test]
fn a_surface_shows_what_waits() -> Result<()> {
    use brotools_surface::Button;
    for pressed in [false, true] {
        let mut desk = Desk::new()?;
        desk.arm(&[1]);
        desk.studio.inputs.pretend("Keys");
        desk.studio.tape.wait.on = true;
        if pressed {
            desk.studio.press_record()?;
        }
        let lights = |desk: &Desk| {
            let lights = desk.studio.shown().lights;
            [Button::Stop, Button::Play, Button::Record].map(|b| lights.contains(&b))
        };
        assert_eq!(lights(&desk), [true, false, pressed]);
        quick(&mut desk)?;
        assert_eq!(lights(&desk), [false, true, pressed]);
        desk.studio.run(Action::Stop)?;
        assert_eq!(lights(&desk), [true, false, false]);
    }
    Ok(())
}
#[test]
fn two_clicks_on_count_off_leave_wait_for_note_on() {
    let mut studio = Studio::default();
    studio.turn_wait();
    studio.turn_count();
    studio.turn_count();
    studio.keep_wait();
    assert!(studio.tape.wait.on && !studio.count.on);
    // One that was turned off long before stays off.
    studio.turn_count();
    studio.turn_count();
    studio.turn_count();
    studio.turn_count();
    studio.keep_wait();
    assert!(!studio.tape.wait.on && !studio.count.on);
}

/// A window that is about to be drawn, and what is shown in which window.
type Seen = Vec<(egui::ViewportId, String, egui::Pos2)>;
thread_local! {
    static SENT: RefCell<Option<(egui::ViewportId, Vec<egui::Event>)>> = const { RefCell::new(None) };
    static SEEN: RefCell<Seen> = const { RefCell::new(vec![]) };
    /// The window that is closed next.
    static CLOSED: std::cell::Cell<Option<egui::ViewportId>> = const { std::cell::Cell::new(None) };
}
fn note_labels(ctx: &egui::Context, id: egui::ViewportId) {
    let names = skin::labels(ctx);
    let labels = ctx.viewport(|v| {
        let all = &v.prev_pass.widgets;
        let rects = all.layers().flat_map(|(_, rects)| rects);
        let label = |r: &egui::WidgetRect| Some((id, names.get(&r.id)?.clone(), r.rect.center()));
        rects.filter_map(label).collect::<Vec<_>>()
    });
    SEEN.with_borrow_mut(|seen| {
        seen.retain(|s| s.0 != id);
        seen.extend(labels);
    });
}
/// The whole app with windows of their own, each of which can be used.
struct Windows(Desk);
impl Windows {
    fn new() -> Result<Self> {
        let mut desk = Desk::new()?;
        desk.ctx.set_embed_viewports(false);
        desk.studio.floats.transport = true;
        // One that can ask for the name of its settings.
        let doc = desk.studio.doc.as_mut().unwrap();
        doc.tracks[0].inserts.push(Insert::new("eq7"));
        desk.studio
            .open_audiosuite(brotools_engine::plugins::spec("trim").unwrap());
        desk.studio
            .editors
            .open
            .push(midi_editor::Editor::new(7, 1));
        egui::Context::set_immediate_viewport_renderer(|ctx, window| {
            let id = window.ids.this;
            let size = vec2(1200., 700.);
            let mut input = egui::RawInput {
                viewport_id: id,
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, size)),
                ..Default::default()
            };
            if let Some((_, events)) = SENT.with_borrow_mut(|s| s.take_if(|s| s.0 == id)) {
                input.events = events;
            }
            let mut info = egui::ViewportInfo::default();
            if CLOSED.get() == Some(id) {
                CLOSED.set(None);
                info.events.push(egui::ViewportEvent::Close);
            }
            input.viewports.insert(id, info);
            let mut show = Some(window.viewport_ui_cb);
            let _ = ctx.run(input, |ctx| {
                note_labels(ctx, id);
                if let Some(mut show) = show.take() {
                    show(ctx);
                }
            });
        });
        Ok(Self(desk))
    }
    fn frame(&mut self, id: egui::ViewportId, events: Vec<egui::Event>) {
        let mut input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(1600., 900.))),
            ..Default::default()
        };
        match id == egui::ViewportId::ROOT {
            true => input.events = events,
            false => SENT.set(Some((id, events))),
        }
        let (ctx, studio) = (self.0.ctx.clone(), &mut self.0.studio);
        let mut frame = eframe::Frame::_new_kittest();
        let _ = ctx.run(input, |ctx| {
            note_labels(ctx, egui::ViewportId::ROOT);
            eframe::App::update(studio, ctx, &mut frame);
        });
        assert!(SENT.take().is_none(), "the window is not there");
    }
    fn key(&mut self, id: egui::ViewportId, modifiers: egui::Modifiers, key: egui::Key) {
        let event = |pressed| egui::Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        };
        self.frame(id, vec![event(true), event(false)]);
    }
    fn click(&mut self, id: egui::ViewportId, name: &str) {
        for _ in 0..3 {
            self.frame(id, vec![]);
        }
        let at = SEEN.with_borrow(|s| s.iter().find(|s| s.0 == id && s.1 == name).map(|s| s.2));
        let pos = at.unwrap_or_else(|| panic!("no {name}"));
        self.frame(id, vec![egui::Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            let button = egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            };
            self.frame(id, vec![button]);
        }
        self.frame(id, vec![egui::Event::PointerGone]);
    }
    fn surface(&mut self, button: brotools_surface::Button) {
        let event = brotools_surface::Event::Button { button, down: true };
        let free = !self.0.studio.asked();
        if self.0.studio.heed_all(vec![(0, event)], free)
            && let Some(live) = &mut self.0.studio.tape.live
        {
            live.stop();
        }
    }
    /// Opens one of these dialogs, or none.
    fn dialog(&mut self, which: Option<&str>) {
        let studio = &mut self.0.studio;
        studio.editors.spot = None;
        studio.dialog = None;
        studio.setup.pretend(false);
        studio.setup.open = false;
        studio.rack = Default::default();
        match which {
            Some("spot") => {
                // One that no window draws stays as it is.
                let mut spot = midi_edit::Spot::pretend();
                spot.owner = Some(99);
                studio.editors.spot = Some(spot);
            }
            Some("start") => {
                studio.setup.open = true;
                studio.setup.pretend(true);
            }
            Some("name") => studio.rack.pretend(),
            Some("count") => {
                let (count, click) = (studio.count.clone(), studio.click.clone());
                studio.dialog = Some(dialogs::Dialog::Count(count, click));
            }
            _ => {}
        }
    }
}
#[test]
fn nothing_begins_a_take_behind_a_dialog() -> Result<()> {
    use brotools_surface::Button;
    use egui::{Key, Modifiers, ViewportId};
    let main = ViewportId::ROOT;
    let transport = ViewportId(egui::Id::new("Transport"));
    let suite = ViewportId::from_hash_of(("audiosuite", 0u64));
    let editor = ViewportId::from_hash_of(("midi editor", 7u64));
    let none = Modifiers::NONE;
    let mut w = Windows::new()?;
    w.0.arm(&[1]);
    // What Play would do: play, record, or begin a pass to punch into.
    for (ready, mode) in [
        (false, Mode::Normal),
        (true, Mode::Normal),
        (false, Mode::Quick),
    ] {
        let begins = ready || mode == Mode::Quick;
        for dialog in ["spot", "start", "name", "count"] {
            // This one holds the session, and covers the main window.
            let holds = dialog == "count";
            type Way<'a> = (&'a str, bool, bool, Box<dyn Fn(&mut Windows)>);
            let ways: Vec<Way> = vec![
                (
                    "F12",
                    true,
                    true,
                    Box::new(move |w| w.key(main, none, Key::F12)),
                ),
                (
                    "Ctrl+Space",
                    true,
                    true,
                    Box::new(move |w| w.key(main, Modifiers::COMMAND, Key::Space)),
                ),
                (
                    "Space",
                    begins,
                    !holds,
                    Box::new(move |w| w.key(main, none, Key::Space)),
                ),
                (
                    "Record",
                    !ready && !holds,
                    true,
                    Box::new(move |w| w.click(main, "Record")),
                ),
                (
                    "Play",
                    begins && !holds,
                    true,
                    Box::new(move |w| w.click(main, "Play")),
                ),
                (
                    "F12 there",
                    true,
                    true,
                    Box::new(move |w| w.key(transport, none, Key::F12)),
                ),
                (
                    "Space there",
                    begins,
                    true,
                    Box::new(move |w| w.key(transport, none, Key::Space)),
                ),
                (
                    "Record there",
                    !ready,
                    !holds,
                    Box::new(move |w| w.click(transport, "Record")),
                ),
                // The window is dim behind a dialog that holds the session.
                (
                    "Play there",
                    begins,
                    !holds,
                    Box::new(move |w| w.click(transport, "Play")),
                ),
                (
                    "AudioSuite",
                    begins,
                    true,
                    Box::new(move |w| w.key(suite, none, Key::Space)),
                ),
                // Its own dialog has the keys.
                (
                    "MIDI Editor",
                    begins,
                    dialog != "spot",
                    Box::new(move |w| w.key(editor, none, Key::Space)),
                ),
                (
                    "surface Record",
                    !ready,
                    true,
                    Box::new(|w| w.surface(Button::Record)),
                ),
                (
                    "surface Play",
                    begins,
                    true,
                    Box::new(|w| w.surface(Button::Play)),
                ),
            ];
            for (name, meant, told, way) in ways {
                if !meant {
                    continue;
                }
                w.0.studio.tape.mode = mode;
                w.0.studio.tape.ready = ready;
                w.0.studio.status.clear();
                w.dialog(Some(dialog));
                way(&mut w);
                let studio = &w.0.studio;
                let case = format!("{name} {dialog} {ready} {begins}: {}", studio.status);
                assert!(studio.dialog_open(), "{case}");
                assert!(
                    studio.tape.live.is_none() && studio.playback.is_none(),
                    "{case}"
                );
                assert_eq!(studio.tape.ready, ready, "{case}");
                assert_eq!(studio.status.contains("close the dialog"), told, "{case}");
            }
        }
    }
    // The recorder of loop passes would ask for its file first.
    for dialog in ["spot", "start", "name", "count"] {
        w.dialog(Some(dialog));
        let passes = record::Passes {
            frames: 48_000,
            count: 2,
        };
        let refused = w.0.studio.begin_take(Some(passes)).unwrap_err();
        assert_eq!(refused.to_string(), DIALOG, "{dialog}");
    }
    // A question goes with its window, within the same frame.
    w.dialog(Some("start"));
    w.frame(main, vec![]);
    assert!(w.0.studio.dialog_open());
    CLOSED.set(Some(ViewportId(egui::Id::new("Session Setup"))));
    w.frame(main, vec![]);
    assert!(!w.0.studio.setup.open && !w.0.studio.dialog_open());
    // Without one all is as it was, and Record can always be taken back.
    w.dialog(Some("spot"));
    w.0.studio.tape.ready = true;
    w.click(main, "Record");
    assert!(!w.0.studio.tape.ready);
    w.dialog(None);
    w.0.studio.tape.mode = Mode::Normal;
    w.key(main, none, Key::F12);
    assert!(w.0.studio.tape.live.is_some());
    w.0.studio.run(Action::Cancel)?;
    w.0.land();
    Ok(())
}
#[test]
fn a_take_ends_behind_a_dialog() -> Result<()> {
    use brotools_surface::Button;
    use egui::{Key, Modifiers, ViewportId};
    let main = ViewportId::ROOT;
    let transport = ViewportId(egui::Id::new("Transport"));
    let suite = ViewportId::from_hash_of(("audiosuite", 0u64));
    let editor = ViewportId::from_hash_of(("midi editor", 7u64));
    let none = Modifiers::NONE;
    type Way<'a> = (&'a str, Box<dyn Fn(&mut Windows)>);
    let ways: Vec<Way> = vec![
        ("F12", Box::new(move |w| w.key(main, none, Key::F12))),
        ("Space", Box::new(move |w| w.key(main, none, Key::Space))),
        (
            "Cancel",
            Box::new(move |w| w.key(main, Modifiers::COMMAND, Key::Period)),
        ),
        ("Record", Box::new(move |w| w.click(main, "Record"))),
        ("Play", Box::new(move |w| w.click(main, "Play"))),
        ("Stop", Box::new(move |w| w.click(main, "Stop"))),
        (
            "F12 there",
            Box::new(move |w| w.key(transport, none, Key::F12)),
        ),
        (
            "Space there",
            Box::new(move |w| w.key(transport, none, Key::Space)),
        ),
        (
            "Cancel there",
            Box::new(move |w| w.key(transport, Modifiers::COMMAND, Key::Period)),
        ),
        (
            "Record there",
            Box::new(move |w| w.click(transport, "Record")),
        ),
        ("Play there", Box::new(move |w| w.click(transport, "Play"))),
        ("Stop there", Box::new(move |w| w.click(transport, "Stop"))),
        (
            "AudioSuite",
            Box::new(move |w| w.key(suite, none, Key::Space)),
        ),
        (
            "MIDI Editor",
            Box::new(move |w| w.key(editor, none, Key::Space)),
        ),
        ("surface Record", Box::new(|w| w.surface(Button::Record))),
        ("surface Play", Box::new(|w| w.surface(Button::Play))),
        ("surface Stop", Box::new(|w| w.surface(Button::Stop))),
    ];
    for dialog in ["spot", "count"] {
        for (name, way) in &ways {
            // The count-off dialog covers the main window and dims the other,
            // and cannot open during a take. The Spot dialog has the keys of
            // its editor.
            let clicks = ["Record", "Play", "Stop"].map(|c| [c.into(), format!("{c} there")]);
            let covered = match dialog {
                "count" => clicks.iter().flatten().any(|c| c == name),
                _ => *name == "MIDI Editor",
            };
            if covered {
                continue;
            }
            let mut w = Windows::new()?;
            w.0.arm(&[1]);
            w.0.record()?;
            w.0.step(40);
            w.dialog(Some(dialog));
            way(&mut w);
            let live = w.0.studio.tape.live.as_ref();
            assert!(live.is_none_or(|l| l.stopping.is_some()), "{name} {dialog}");
            w.0.land();
            let kept = !name.starts_with("Cancel");
            assert_eq!(w.0.clips(1).len(), usize::from(kept), "{name} {dialog}");
        }
    }
    Ok(())
}
#[test]
fn the_buttons_of_the_wait_are_refused_behind_a_dialog() -> Result<()> {
    let transport = egui::ViewportId(egui::Id::new("Transport"));
    let mut w = Windows::new()?;
    w.0.studio.floats.parts.midi = true;
    w.0.arm(&[1]);
    let on = |w: &Windows| (w.0.studio.tape.wait.on, w.0.studio.count.on);
    for name in [wait::NAME, count::TOLD] {
        waits(&mut w.0, Mode::Normal)?;
        for dialog in ["spot", "count"] {
            w.dialog(Some(dialog));
            w.0.studio.status.clear();
            w.click(transport, name);
            assert!(w.0.studio.waiting(), "{name} {dialog}");
            assert_eq!(on(&w), (true, false), "{name} {dialog}");
            assert!(w.0.studio.status.contains("close the dialog"));
        }
        w.dialog(None);
        w.click(transport, name);
        assert!(!w.0.studio.waiting());
        assert_eq!(on(&w), (false, name == count::TOLD));
    }
    // Nor does it take the place of Count Off there.
    w.dialog(Some("spot"));
    w.click(transport, wait::NAME);
    assert_eq!(on(&w), (false, true));
    // That one alone can still be turned off.
    w.click(transport, count::TOLD);
    assert_eq!(on(&w), (false, false));
    Ok(())
}
/// Playback is paused here, having begun at 2000.
fn halted(desk: &mut Desk) -> Result<u64> {
    desk.studio.cursor = 2000;
    desk.rig = Rig::new(4, RATE, 256);
    desk.studio.run(Action::Play)?;
    desk.step(20);
    desk.studio.run(Action::Pause)?;
    desk.step(1);
    assert!(desk.studio.paused && desk.studio.cursor > 3000);
    Ok(desk.studio.cursor)
}
#[test]
fn a_take_goes_back_to_its_start_unless_the_cursor_follows() -> Result<()> {
    for follows in [false, true] {
        for how in [Action::Stop, Action::Play, Action::Cancel] {
            let mut desk = Desk::new()?;
            desk.studio.preferences.follows = follows;
            desk.arm(&[1]);
            desk.studio.cursor = 5000;
            desk.studio.span = Some(tools::Span::over(1..=1, &(5000..5000)));
            desk.record()?;
            desk.step(60);
            let canceled = matches!(how, Action::Cancel);
            desk.studio.run(how)?;
            desk.land();
            let there = desk.studio.cursor;
            assert_eq!(there == 5000, !follows || canceled, "{there}");
            let point = desk.studio.span.as_ref().map(tools::Span::range);
            assert!(point.is_none_or(|r| r == (there..there)), "{there}");
            assert!(there == 5000 || there > 15_000);
        }
        // Also with a selection, and with a pass that was punched.
        let mut desk = Desk::new()?;
        desk.studio.preferences.follows = follows;
        desk.arm(&[1]);
        desk.studio.span = Some(tools::Span::over(1..=1, &(4000..9000)));
        desk.record()?;
        desk.land();
        assert_eq!(desk.studio.cursor, if follows { 9000 } else { 4000 });
        desk.studio.span = None;
        desk.studio.cursor = 5000;
        quick(&mut desk)?;
        desk.step(30);
        desk.studio.press_record()?;
        desk.step(30);
        desk.studio.run(Action::Stop)?;
        desk.land();
        assert_eq!(desk.studio.cursor == 5000, !follows);
    }
    Ok(())
}
#[test]
fn a_take_after_a_pause_begins_where_that_was() -> Result<()> {
    for waited in [false, true] {
        let mut desk = Desk::new()?;
        desk.arm(&[1]);
        let there = halted(&mut desk)?;
        if waited {
            waits(&mut desk, Mode::Normal)?;
            assert_eq!(desk.studio.cursor, there);
            let note = [played(&[0x90, 60, 80])];
            assert!(desk.studio.follow_wait(&desk.ctx, &note));
        } else {
            desk.record()?;
        }
        desk.step(60);
        desk.studio.run(Action::Stop)?;
        desk.land();
        assert_eq!(desk.clips(1)[0].start, there, "{waited}");
        assert_eq!(desk.studio.cursor, there);
    }
    Ok(())
}
#[test]
fn a_selection_comes_before_a_pause_in_it() -> Result<()> {
    for waited in [false, true] {
        let mut desk = Desk::new()?;
        desk.arm(&[1]);
        desk.studio.span = Some(tools::Span::over(1..=1, &(4000..12_000)));
        desk.studio.cursor = 4000;
        desk.rig = Rig::new(4, RATE, 256);
        desk.studio.run(Action::Play)?;
        desk.step(10);
        desk.studio.run(Action::Pause)?;
        assert!(desk.studio.paused && desk.studio.cursor > 5000);
        if waited {
            waits(&mut desk, Mode::Normal)?;
            let note = [played(&[0x90, 60, 80])];
            assert!(desk.studio.follow_wait(&desk.ctx, &note));
        } else {
            desk.record()?;
        }
        desk.land();
        let clip = &desk.clips(1)[0];
        assert_eq!((clip.start, clip.frames), (4000, 8000), "{waited}");
        assert_eq!(desk.studio.cursor, 4000);
    }
    Ok(())
}
#[test]
fn a_take_that_cannot_begin_leaves_the_cursor_where_the_pause_was() -> Result<()> {
    let mut desk = Desk::new()?;
    desk.studio.span = Some(tools::Span::over(1..=1, &(2000..12_000)));
    let there = halted(&mut desk)?;
    let ports = desk.studio.ears.ports.as_mut().ok_or("no ports")?;
    ports.input = Box::new(|_, _, _| Err("no such input".into()));
    desk.arm(&[1]);
    assert_eq!(
        desk.record().unwrap_err().to_string(),
        "the default input: no such input"
    );
    assert!(desk.studio.tape.live.is_none());
    assert_eq!(desk.studio.cursor, there);
    // The pause is still there, and ends where it would have.
    desk.studio.run(Action::Pause)?;
    assert!(desk.studio.playback.is_some());
    desk.step(80);
    assert_eq!(desk.studio.transport_status, "End of selection");
    assert_eq!(desk.studio.cursor, 2000);
    Ok(())
}
#[test]
fn home_ends_a_take_and_a_wait() -> Result<()> {
    let mut desk = Desk::new()?;
    desk.arm(&[1]);
    desk.studio.cursor = 5000;
    waits(&mut desk, Mode::Normal)?;
    desk.studio.run(Action::Home)?;
    assert!(!desk.studio.waiting() && desk.studio.cursor == 0);
    desk.studio.run(Action::Wait)?;
    desk.studio.cursor = 5000;
    desk.record()?;
    desk.step(30);
    assert!(desk.studio.run(Action::Pause).is_err());
    assert!(desk.studio.tape.live.is_some());
    desk.studio.run(Action::Home)?;
    desk.land();
    assert_eq!(desk.clips(1).len(), 1);
    assert_eq!(desk.studio.cursor, 0);
    desk.studio.preferences.follows = true;
    desk.studio.cursor = 24_000;
    desk.record()?;
    desk.step(30);
    desk.studio.run(Action::Home)?;
    desk.land();
    assert_eq!(desk.studio.cursor, 0);
    Ok(())
}
#[test]
fn the_keypad_ends_a_take_and_changes_nothing_else_in_it() -> Result<()> {
    for apart in [false, true] {
        for name in ['0', '3'] {
            let mut desk = Desk::new()?;
            desk.studio.keypad.choices.apart = apart;
            desk.arm(&[1]);
            desk.record()?;
            desk.step(20);
            let ctx = egui::Context::default();
            let mut time = 1.;
            let mut press = |desk: &mut Desk, name| {
                time += 0.1;
                let keys = vec![keypad::tests::key(name)];
                keypad::tests::frame(&ctx, &mut desk.studio, time, keys);
            };
            for idle in ['1', '2', '4', '5', '6', '.', '1', '.'] {
                press(&mut desk, idle);
                let live = desk.studio.tape.live.as_ref();
                assert!(live.is_some_and(|l| l.stopping.is_none()), "{idle}");
                assert!(desk.studio.tape.mode == Mode::Normal, "{idle}");
            }
            if apart {
                press(&mut desk, 'E');
                let live = desk.studio.tape.live.as_ref();
                assert!(live.is_some_and(|l| l.stopping.is_none()));
            }
            press(&mut desk, name);
            let live = desk.studio.tape.live.as_ref();
            assert!(live.is_none_or(|l| l.stopping.is_some()), "{name} {apart}");
            desk.land();
            assert_eq!(desk.studio.doc.as_ref().unwrap().tracks[1].clips.len(), 1);
        }
    }
    Ok(())
}
#[test]
fn three_on_the_keypad_punches_in_and_out() -> Result<()> {
    let mut desk = Desk::new()?;
    desk.studio.tape.mode = Mode::Quick;
    desk.arm(&[1]);
    let ctx = egui::Context::default();
    let mut time = 1.;
    let mut press = |desk: &mut Desk, name| {
        time += 0.1;
        let keys = vec![keypad::tests::key(name)];
        keypad::tests::frame(&ctx, &mut desk.studio, time, keys);
    };
    desk.rig = Rig::new(4, RATE, 256);
    press(&mut desk, '0');
    desk.step(20);
    for on in [true, false] {
        press(&mut desk, '3');
        let live = desk.studio.tape.live.as_ref();
        assert_eq!(live.map(Live::button), Some(on));
        desk.step(20);
    }
    press(&mut desk, '0');
    desk.land();
    assert_eq!(desk.studio.doc.as_ref().unwrap().tracks[1].clips.len(), 1);
    Ok(())
}
#[test]
fn a_number_on_the_keypad_leaves_a_take_alone() -> Result<()> {
    let modes = [Mode::Normal, Mode::Quick];
    for (mode, dialog) in modes
        .into_iter()
        .zip([true, false])
        .chain([(Mode::Quick, true)])
    {
        let mut desk = Desk::new()?;
        desk.arm(&[1]);
        desk.studio.tape.mode = mode;
        desk.record()?;
        desk.step(20);
        let ctx = egui::Context::default();
        let punched = |desk: &Desk| {
            let live = desk.studio.tape.live.as_ref();
            live.is_some_and(|l| l.stopping.is_none())
        };
        let told = desk.studio.tape.live.as_ref().unwrap().told();
        let mut time = 1.;
        // It holds the session, so that only what ends a take is free.
        desk.studio.setup_open = dialog;
        for name in ".3..0.".chars() {
            time += 0.1;
            let keys = vec![keypad::tests::key(name)];
            keypad::tests::frame(&ctx, &mut desk.studio, time, keys);
            assert!(punched(&desk) && desk.studio.asked() == dialog, "{name}");
            let now = desk.studio.tape.live.as_ref().unwrap().told();
            assert_eq!(now, told, "{name}");
        }
        assert_eq!(desk.studio.status, format!("Error · {BUSY}"));
        desk.studio.tape.live.as_mut().unwrap().stop();
        desk.land();
    }
    Ok(())
}
#[test]
fn a_key_that_was_meant_for_a_take_begins_no_other() -> Result<()> {
    for name in ['3', '0', 'E'] {
        let mut desk = Desk::new()?;
        desk.studio.keypad.choices.apart = name == 'E';
        desk.arm(&[1]);
        desk.record()?;
        desk.step(20);
        desk.studio.tape.live.as_mut().unwrap().stop();
        // Its files are written, and the window has not seen it yet.
        let since = Instant::now();
        let ready = |desk: &Desk| {
            let live = desk.studio.tape.live.as_ref();
            let written = live.and_then(|l| l.written.as_ref());
            written.is_some_and(|w| w.is_finished())
        };
        while !ready(&desk) {
            assert!(since.elapsed() < Duration::from_secs(20));
            desk.turn();
            if desk.studio.tape.live.as_ref().unwrap().written.is_none() {
                desk.poll();
            }
            thread::sleep(Duration::from_millis(1));
        }
        desk.studio.tape.ready = true;
        let ctx = egui::Context::default();
        let keys = vec![keypad::tests::key(name)];
        keypad::tests::frame(&ctx, &mut desk.studio, 1., keys);
        assert!(desk.studio.tape.live.is_none(), "{name}");
        assert!(desk.studio.playback.is_none() || desk.studio.paused);
        assert_eq!(desk.clips(1).len(), 1, "{name}");
    }
    Ok(())
}
#[test]
fn the_keypad_ends_a_take_beside_a_button_with_the_focus() -> Result<()> {
    for name in ['3', '0'] {
        let mut desk = Desk::new()?;
        desk.arm(&[1]);
        desk.studio.floats.transport = true;
        desk.record()?;
        desk.step(20);
        let ctx = egui::Context::default();
        prepare(&ctx);
        ctx.set_embed_viewports(false);
        let mut time = 1.;
        let mut frame = |desk: &mut Desk, events| {
            time += 0.1;
            keypad::tests::press_in_windows(events);
            keypad::tests::frame(&ctx, &mut desk.studio, time, vec![]);
        };
        let tab = egui::Event::Key {
            key: egui::Key::Tab,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        };
        frame(&mut desk, vec![]);
        frame(&mut desk, vec![tab]);
        frame(&mut desk, vec![]);
        frame(&mut desk, vec![]);
        let window = egui::ViewportId(egui::Id::new("Transport"));
        assert!(keypad::tests::has_focus(&ctx, window));
        assert!(desk.studio.tape.live.as_ref().unwrap().stopping.is_none());
        frame(&mut desk, vec![keypad::tests::key(name)]);
        keypad::tests::press_in_windows(vec![]);
        let live = desk.studio.tape.live.as_ref();
        assert!(live.is_none_or(|l| l.stopping.is_some()), "{name}");
        desk.land();
    }
    Ok(())
}
#[test]
fn a_chosen_take_lane_can_be_muted_during_a_take() -> Result<()> {
    let mut desk = Desk::new()?;
    let doc = desk.studio.doc.as_mut().unwrap();
    let take = |lane| {
        let (group, side) = (1, 0);
        Some(brotools_engine::Take { group, lane, side })
    };
    doc.tracks[0].take = take(0);
    doc.tracks[0].inserts = vec![brotools_engine::plugins::Insert::new("eq7")];
    let mut lane = doc.tracks[0].clone();
    (lane.name, lane.take) = ("Chosen".into(), take(1));
    // Its main lane is not prepared then, and need not be to stay silent.
    doc.tracks[0].mute = true;
    doc.tracks.push(lane);
    desk.arm(&[2]);
    desk.record()?;
    desk.step(10);
    for mute in [true, false] {
        let mut next = desk.studio.doc.as_ref().unwrap().tracks[4].clone();
        next.mute = mute;
        desk.studio.answer(4, tracks::Ask::Mix(Box::new(next)));
        let doc = desk.studio.doc.as_ref().unwrap();
        assert_eq!((doc.tracks[4].mute, doc.tracks[0].mute), (mute, true));
        assert!(
            !desk.studio.status.starts_with("Error"),
            "{}",
            desk.studio.status
        );
        assert!(desk.studio.tape.live.is_some() && desk.studio.playback.is_some());
    }
    desk.studio.run(Action::Stop)?;
    desk.land();
    Ok(())
}
#[test]
fn a_take_goes_on_with_outputs_beside_the_master() -> Result<()> {
    let mut desk = Desk::new()?;
    let doc = desk.studio.doc.as_mut().unwrap();
    doc.outputs = vec![brotools_engine::HardwareOutput {
        name: "Cans".into(),
        first: 2,
        stereo: true,
        ..Default::default()
    }];
    for i in [0, 1] {
        doc.tracks[i].routing.sends = vec![brotools_engine::Send {
            bus: "Cans".into(),
            gain: 1.,
            pre_fader: true,
            ..Default::default()
        }];
    }
    desk.arm(&[1]);
    desk.record()?;
    desk.step(10);
    for i in [0, 1] {
        let mut next = desk.studio.doc.as_ref().unwrap().tracks[i].clone();
        (next.gain, next.mute) = (0.5, true);
        desk.studio.answer(i, tracks::Ask::Mix(Box::new(next)));
        desk.studio
            .answer(i, tracks::Ask::Solo(solo::Press::Toggle));
        desk.step(5);
        assert!(desk.studio.tape.live.is_some(), "{}", desk.studio.status);
        assert!(
            !desk.studio.status.starts_with("Error"),
            "{}",
            desk.studio.status
        );
    }
    desk.studio.run(Action::Stop)?;
    desk.land();
    assert_eq!(desk.clips(1).len(), 1);
    Ok(())
}
#[test]
fn tab_moves_the_selection_and_not_a_running_take() -> Result<()> {
    for on in [false, true] {
        let mut desk = Desk::new()?;
        desk.arm(&[1]);
        desk.studio.cursor = 5000;
        desk.record()?;
        desk.step(20);
        desk.studio.tab_to_transients(on);
        desk.studio.mark(tools::Span::over(0..=0, &(100..100)))?;
        let at = desk.studio.cursor;
        assert!(at > 5000);
        let step = |back, extend| tabbing::Step { back, extend };
        let end = desk.clips(0)[0].frames;
        let mut to = |step| {
            desk.studio.tab(&[step]);
            let since = Instant::now();
            // The take goes on while the recording is looked through.
            while desk.studio.status.ends_with('…') {
                assert!(since.elapsed() < Duration::from_secs(60));
                desk.step(1);
                desk.studio.poll_tabs(&desk.ctx.clone());
            }
            desk.studio.span.as_ref().unwrap().range()
        };
        let next = to(step(false, false));
        assert!(next.is_empty() && next.start > 100 && next.start <= end);
        // It goes back from there, not from what is heard.
        assert_eq!(to(step(true, true)).end, next.start);
        assert!(on || next.start == end);
        assert!(desk.studio.cursor >= at && desk.studio.tape.live.is_some());
        desk.studio.run(Action::Stop)?;
        desk.land();
        assert_eq!(desk.studio.status, "Recorded 1 track");
    }
    Ok(())
}

#[test]
fn clips_wait_in_the_list_while_a_take_runs() -> Result<()> {
    let mut desk = Desk::new()?;
    desk.arm(&[1]);
    desk.record()?;
    desk.step(20);
    let before = desk.studio.doc.clone().unwrap();
    let row = before.clip_list().into_keys().next().unwrap();
    let clip = before.tracks[0].clips[0].clone();
    let studio = &mut desk.studio;
    let held = studio.grip(vec![clip])?;
    for onto in [Some(0), None] {
        assert!(studio.put_listed(&held, onto, 0).is_err());
    }
    assert!(studio.rename_listed(vec![(row, "New".into())]).is_err());
    assert!(studio.clear_listed(true).is_err());
    assert_eq!(studio.doc.as_ref(), Some(&before));
    // The take goes on, and what it recorded stays when its clip is deleted.
    assert!(studio.tape.live.is_some());
    desk.step(20);
    desk.studio.run(Action::Stop)?;
    desk.land();
    let recorded = desk.clips(1)[0].media.clone();
    desk.studio.selection = Some((1, 0));
    desk.studio.run(Action::Delete)?;
    let loose = &desk.studio.doc.as_ref().unwrap().loose;
    assert!(loose.iter().any(|c| c.media == recorded));
    Ok(())
}
#[test]
fn playback_goes_on_when_a_clip_is_placed() -> Result<()> {
    let mut desk = Desk::new()?;
    desk.studio.action(Action::Play);
    desk.step(20);
    assert!(desk.studio.playback.is_some(), "{}", desk.studio.status);
    let clip = desk.studio.doc.as_ref().unwrap().tracks[0].clips[0].clone();
    desk.studio.mode = tools::Mode::Slip;
    let at = u64::from(RATE) / 2;
    let held = desk.studio.grip(vec![clip])?;
    desk.studio.put_listed(&held, Some(0), at)?;
    assert!(desk.studio.playback.is_some(), "{}", desk.studio.status);
    assert!(desk.clips(0).iter().any(|c| c.start == at));
    desk.step(20);
    Ok(())
}
#[test]
fn takes_go_to_the_playlist_that_shows() -> Result<()> {
    use playlists::Act;
    let mut desk = Desk::new()?;
    let fresh = board::Do::Playlist(Act::Fresh {
        copy: false,
        every: false,
    });
    desk.arm(&[1]);
    let take = |desk: &mut Desk| -> Result<()> {
        desk.studio.cursor = 0;
        desk.record()?;
        desk.step(30);
        // Nothing switches under a running take.
        let before = desk.studio.doc.clone();
        desk.studio.track_do_on(1, fresh);
        assert_eq!(desk.studio.status, format!("Error · {BUSY}"));
        assert_eq!(desk.studio.doc, before);
        desk.studio.run(Action::Stop)?;
        desk.land();
        Ok(())
    };
    take(&mut desk)?;
    let first = desk.clips(1).to_vec();
    desk.studio.track_do_on(1, fresh);
    // The track stays armed under its new name, which its files get.
    assert!(desk.studio.arm.has(1) && desk.clips(1).is_empty());
    take(&mut desk)?;
    assert!(desk.clips(1)[0].media.ends_with("Kick.01_01.wav"));
    let doc = desk.studio.doc.clone().unwrap();
    let lane = doc.playlists(1)[0].lane;
    assert_eq!(doc.tracks[lane].clips, first);
    // The files of a playlist that is not showing keep their names.
    let kept = desk.studio.history.media(&doc);
    assert!(kept.filter(|f| f.0 == first[0].media).count() > 0);
    // Passes of a loop are more playlists of the same track.
    looped(&mut desk, 0..48000, 520)?;
    let doc = desk.studio.doc.clone().unwrap();
    let names = doc.playlists(1).into_iter().map(|p| (p.name, p.aside));
    assert_eq!(
        names.collect::<Vec<_>>(),
        [
            ("Kick".into(), true),
            ("Kick.01".into(), false),
            ("Kick.01 · Take 2".into(), false),
            ("Kick.01 · Take 3".into(), false),
        ]
    );
    desk.studio.run(Action::Undo(false))?;
    desk.studio
        .track_do_on(1, board::Do::Playlist(Act::Step(false)));
    assert_eq!(desk.clips(1), first);
    Ok(())
}
