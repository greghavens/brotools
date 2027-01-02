//! Two people and one folder.
use super::*;

fn begin(dir: &Path, who: &str, shared: &Path) -> Result<(PathBuf, Session)> {
    let home = dir.join(who);
    fs::create_dir(&home)?;
    let file = home.join(format!("{who}.wav"));
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 48_000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut wav = hound::WavWriter::create(&file, spec)?;
    (0..4_800).try_for_each(|n| wav.write_sample((n % 99) as i16 + who.len() as i16))?;
    wav.finalize()?;
    let path = home.join("Song.brotools");
    let mut doc = Session::stems(&path, &[file])?;
    doc.set_member(Some(Member::new(shared.into(), who)?));
    doc.save_new(&path)?;
    Ok((path, doc))
}
#[test]
fn two_sessions_share_tracks_through_a_folder() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let shared = dir.path().join("Song Shared");
    create(&shared, "Song", 48_000)?;
    let (ann_path, mut ann) = begin(dir.path(), "Ann", &shared)?;
    let (ben_path, mut ben) = begin(dir.path(), "Benjamin", &shared)?;
    let (mut hers, mut his) = (Reader::default(), Reader::default());
    // Ann posts a track with its recording, and Ben loads it beside his own.
    let post = |doc: &mut Session, path: &Path, reader: &mut Reader| -> Result<PostId> {
        let unit = doc.shared_unit(0);
        let base = doc.stake(&unit).and_then(|s| s.base.clone());
        let then = doc.clone();
        let stake = doc.post_track(path, &unit, base, reader)?;
        doc.note_posted(&then, &unit, &stake)?;
        Ok(stake.base.unwrap())
    };
    let first = post(&mut ann, &ann_path, &mut hers)?;
    assert!(!ann.is_unposted(&[0]));
    let board = his.read(&shared)?;
    let track = board.tracks.keys().next().unwrap().clone();
    let load = |doc: &mut Session, path: &Path, board: &Board, id: &PostId, apart| -> Result<()> {
        let version = board.version(id).ok_or("no such post")?.clone();
        let tracks = doc
            .fetch_track(path, &version, &mut MediaPool::default())
            .map_err(|e| e.why().to_owned())?;
        let unit = doc.shared_tracks().remove(&version.track);
        let from = unit.and_then(|u| doc.stake(&u)?.base.clone());
        let one = Arrived {
            id: id.clone(),
            version,
            tracks,
            from,
            apart,
            over: None,
        };
        match doc
            .load_tracks(vec![one], path, &mut MediaPool::default())
            .pop()
        {
            None => Ok(()),
            Some((_, why)) => Err(why.why().into()),
        }
    };
    load(&mut ben, &ben_path, &board, &first, false)?;
    let mine = ben.shared_tracks()[&track][0];
    assert_eq!(ben.tracks[mine].name, "Ann");
    // Its recording is stored by hash, and the clip is called as Ann sees it.
    assert_eq!(ben.tracks[mine].clips[0].listed_name(), "Ann");
    let hash = |path: &Path, doc: &Session, i: usize| {
        file_sha256(&parent(path).join(&doc.tracks[i].clips[0].media))
    };
    assert_eq!(hash(&ben_path, &ben, mine)?, hash(&ann_path, &ann, 0)?);
    ben.prepare(&ben_path)?;
    // What is not posted stays, whatever comes from others.
    ann.tracks[0].gain = 0.5;
    ann.tracks[0].clips[0].props.name = Some("Verse".into());
    let second = post(&mut ann, &ann_path, &mut hers)?;
    ben.tracks[mine].gain = 0.25;
    let board = his.read(&shared)?;
    let before = ben.clone();
    assert!(load(&mut ben, &ben_path, &board, &second, false).is_err());
    assert_eq!(ben, before);
    load(&mut ben, &ben_path, &board, &second, true)?;
    assert_eq!(ben.tracks.last().unwrap().gain, 0.5);
    assert_eq!(ben.tracks.last().unwrap().clips[0].listed_name(), "Verse");
    ben.tracks.pop();
    // Both take the track at once, each before the post of the other has arrived.
    let away = dir.path().join("away");
    let take = |doc: &Session, reader: &mut Reader| {
        let what = What::Take {
            track: track.clone(),
            seize: false,
        };
        doc.member().unwrap().send(reader, what)
    };
    let one = take(&ann, &mut hers)?;
    fs::rename(shared.join(POSTS).join(one.file()), &away)?;
    let two = take(&ben, &mut his)?;
    fs::rename(&away, shared.join(POSTS).join(one.file()))?;
    let [a, b] = [hers.read(&shared)?, his.read(&shared)?];
    assert_eq!(a, b);
    let (won, lost) = if one < two { (one, two) } else { (two, one) };
    assert_eq!(a.tracks[&track].owner.as_ref(), Some(&won.author));
    assert_eq!(a.refused, [(lost, track.clone())]);
    // Ben posts over what Ann has posted since he loaded, which comes to nothing and
    // is told.
    let unit = ben.shared_unit(mine);
    let late = ben.post_track(&ben_path, &unit, Some(first), &mut his)?;
    let late = late.base.unwrap();
    let board = his.read(&shared)?;
    assert_eq!(board.tracks[&track].latest, Some(second));
    assert!(board.tracks[&track].lost.iter().eq([&late]));
    // Half a file is waited for and named, and nothing leads out of the folder.
    let file = shared.join(POSTS).join(late.file());
    let whole = fs::read(&file)?;
    fs::write(&file, &whole[..whole.len() / 2])?;
    let half = Reader::default().read(&shared)?;
    assert!(half.held[0].0 == late && half.tracks[&track].lost.is_empty());
    fs::write(&file, whole)?;
    let mut version = board.version(&late).unwrap().clone();
    version.tracks[0].clips[0].media = "../../secret.wav".into();
    assert!(
        ben.fetch_track(&ben_path, &version, &mut MediaPool::default())
            .is_err()
    );
    Ok(())
}
#[test]
fn a_shared_session_goes_on_without_what_is_lost() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let shared = dir.path().join("Song Shared");
    create(&shared, "Song", 48_000)?;
    let (path, ann) = begin(dir.path(), "Ann", &shared)?;
    let ben = Member::new(shared.clone(), "Benjamin")?;
    let (mut hers, mut his) = (Reader::default(), Reader::default());
    let say = |who: &Member, reader: &mut Reader, text: &str| {
        who.send(reader, What::Say { text: text.into() })
    };
    let said = |board: &Board| {
        let all = board.said.iter().map(|s| s.2.clone());
        all.collect::<Vec<_>>().join(" ")
    };
    // A post with the highest clock there is holds only its own author back.
    let wild = Member::new(shared.clone(), "Wild")?;
    let id = PostId {
        author: wild.id.clone(),
        number: 1,
    };
    let text = serde_json::to_vec(&Post {
        format: FORMAT,
        id: id.clone(),
        name: "Wild".into(),
        clock: LATEST - 1,
        time: 0,
        what: What::Join,
    })?;
    let whole = [format!("{}\n", sha256(&text)).into_bytes(), text].concat();
    fs::write(shared.join(POSTS).join(id.file()), whole)?;
    let me = ann.member().unwrap();
    let track = ann.post_track(&path, &[0], None, &mut hers)?.track;
    let what = What::Take {
        track: track.clone(),
        seize: false,
    };
    me.send(&mut hers, what)?;
    let lost = say(me, &mut hers, "one")?;
    say(me, &mut hers, "two")?;
    say(&ben, &mut his, "three")?;
    // One that is gone for good holds back its author until somebody goes on without it.
    fs::remove_file(shared.join(POSTS).join(lost.file()))?;
    let board = his.read(&shared)?;
    assert_eq!(said(&board), "three");
    let held = |board: &Board| {
        let all = board.held.iter().map(|h| h.0.clone());
        all.collect::<Vec<_>>()
    };
    assert!(held(&board).contains(&lost) && held(&board).contains(&id));
    assert!(say(me, &mut hers, "four").is_err());
    ben.send(&mut his, What::Without { post: lost.clone() })?;
    say(me, &mut hers, "four")?;
    let board = his.read(&shared)?;
    assert_eq!(board, hers.read(&shared)?);
    assert_eq!(said(&board), "two three four");
    assert_eq!((&board.without[&lost], held(&board)), (&ben.id, vec![id]));
    // Two whose posts are gone on both sides do not wait for each other.
    let (a, b) = (say(me, &mut hers, "five")?, say(&ben, &mut his, "six")?);
    ben.send(&mut his, What::Without { post: a.clone() })?;
    me.send(&mut hers, What::Without { post: b.clone() })?;
    for gone in [a, b] {
        fs::remove_file(shared.join(POSTS).join(gone.file()))?;
    }
    assert_eq!(held(&his.read(&shared)?).len(), 1);
    // One who leaves owns nothing any more, and the session stays as it was.
    assert_eq!(board.tracks[&track].owner.as_ref(), Some(&me.id));
    me.send(&mut hers, What::Leave)?;
    let board = his.read(&shared)?;
    assert!(board.left.contains(&me.id) && board.tracks[&track].owner.is_none());
    let mut alone = ann.clone();
    alone.leave_shared();
    assert!(alone.member().is_none() && alone.tracks[0].clips == ann.tracks[0].clips);
    // What is made from a recording that came by its hash is called like the clip.
    let mut clip = ann.tracks[0].clips[0].clone();
    assert_eq!(clip.stem_of(&clip.media), "Ann");
    clip.media = format!("{LOADED}/{}.wav", sha256(b"")).into();
    clip.props.name = Some("Verse 1".into());
    assert_eq!(clip.stem_of(&clip.media), "Verse 1");
    Ok(())
}
#[test]
fn a_shared_session_has_one_tempo_and_the_same_folders_and_groups() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let shared = dir.path().join("Song Shared");
    create(&shared, "Song", 48_000)?;
    let (ann_path, mut ann) = begin(dir.path(), "Ann", &shared)?;
    let (ben_path, mut ben) = begin(dir.path(), "Benjamin", &shared)?;
    let (mut hers, mut his) = (Reader::default(), Reader::default());
    // As the program does it: whoever edits or loads has tracks go along with the tempo.
    let post = |doc: &mut Session, path: &Path, reader: &mut Reader, track: &str| {
        let then = doc.clone();
        if is_thing(track) {
            let stake = doc.post_thing(track, doc.base_of(track, None), reader)?;
            doc.set_thing(stake.clone())?;
            return Result::Ok(stake.base.unwrap());
        }
        let i = doc.tracks.iter().position(|t| t.name == track).unwrap();
        let unit = doc.shared_unit(i);
        let base = doc.stake(&unit).and_then(|s| s.base.clone());
        let stake = doc.post_track(path, &unit, base, reader)?;
        doc.note_posted(&then, &unit, &stake)?;
        Ok(stake.base.unwrap())
    };
    let load = |doc: &mut Session, path: &Path, board: &Board, only: &dyn Fn(&str) -> bool| {
        let mut all = Vec::new();
        for (track, own) in board.tracks.iter().filter(|t| only(t.0)) {
            let (id, here) = (own.latest.clone().unwrap(), doc.shared_tracks());
            let version = board.version(&id).unwrap().clone();
            let from = doc.base_of(track, here.get(track));
            if from.as_ref() != Some(&id) {
                all.push(Arrived {
                    tracks: doc
                        .fetch_track(path, &version, &mut MediaPool::default())
                        .unwrap(),
                    id,
                    version,
                    from,
                    apart: false,
                    over: None,
                });
            }
        }
        let before = doc.clone();
        let refused = doc.load_tracks(all, path, &mut MediaPool::default());
        doc.settle(Some(&before)).unwrap();
        refused
    };
    let beat = |doc: &mut Session, micros: u32| {
        let (before, mut song) = (doc.clone(), doc.gathered());
        song.events = vec![song::sign(0, 0x51, micros.to_be_bytes()[1..].to_vec())];
        doc.put_song(song)?;
        doc.settle(Some(&before))
    };
    let tempo = |track: &str| track == TEMPO;
    let rest = |track: &str| track != TEMPO;
    ann.tracks[0].props.timebase = Some(Timebase::Ticks);
    ann.tracks[0].clips[0].start = 48_001;
    // At first nobody shares a tempo, and it has its places from the usual one.
    post(&mut ann, &ann_path, &mut hers, "Ann")?;
    beat(&mut ann, 600_000)?;
    assert_eq!(ann.tracks[0].clips[0].start, 57_601);
    assert!(!ann.is_unposted(&[0]));
    ann.add_folder("Band", 0, true)?;
    let vca = ann.add_vca("Level", 2)?;
    let one = [1].into();
    ann.move_tracks(&one, 1, Some(0))?;
    ann.put_group(Group::new(3, "All of it"), &one, Some(vca), false)?;
    ann.locations.push(Location {
        number: 1,
        name: "Verse".into(),
        start: 4_800,
        end: None,
        comments: String::new(),
        general: Default::default(),
    });
    for what in [TEMPO, "Band", "Ann", "Level", MARKERS, GROUPS] {
        post(&mut ann, &ann_path, &mut hers, what)?;
    }
    let board = his.read(&shared)?;
    // What is in a folder or a group waits until the rest of it is there.
    let band = |track: &str| board.tracks[track].name != "Band";
    let (mut early, both) = (ben.clone(), |t: &str| rest(t) && band(t));
    assert_eq!(load(&mut early, &ben_path, &board, &both).len(), 2);
    assert_eq!(load(&mut ben, &ben_path, &board, &tempo), []);
    assert_eq!(load(&mut ben, &ben_path, &board, &rest), []);
    let at = |doc: &Session, name: &str| doc.tracks.iter().position(|t| t.name == name).unwrap();
    let [band, own, level] = ["Band", "Ann", "Level"].map(|n| at(&ben, n));
    assert_eq!(ben.members(band), [own].into());
    assert_eq!(ben.tracks[band].kind(), Kind::RoutingFolder);
    assert_eq!(ben.group_members(3), [own].into());
    assert_eq!(ben.tracks[level].props.vca.unwrap().group, Some(3));
    assert_eq!(ben.locations, ann.locations);
    assert_eq!(ben.tracks[own].clips[0].start, 57_601);
    let clean = |doc: &Session| {
        let things = THINGS.iter().all(|t| !doc.is_thing_unposted(t.0));
        things && doc.shared_tracks().values().all(|u| !doc.is_unposted(u))
    };
    assert!(clean(&ann) && clean(&ben));
    // A track by ticks goes along with the tempo of the other one, and is no change.
    ann.tracks[1].gain = 0.5;
    post(&mut ann, &ann_path, &mut hers, "Ann")?;
    beat(&mut ann, 500_000)?;
    assert!(ann.is_thing_unposted(TEMPO) && !ann.is_unposted(&[1]));
    post(&mut ann, &ann_path, &mut hers, TEMPO)?;
    let board = his.read(&shared)?;
    assert_eq!(load(&mut ben, &ben_path, &board, &tempo), []);
    assert_eq!(load(&mut ben, &ben_path, &board, &rest), []);
    assert_eq!(ben.tracks[own].clips[0].start, 48_001);
    assert!(clean(&ben));
    // One who comes later gets it in the tempo of now, and it still goes along.
    let (cat_path, mut cat) = begin(dir.path(), "Catherine", &shared)?;
    assert_eq!(load(&mut cat, &cat_path, &board, &tempo), []);
    assert_eq!(load(&mut cat, &cat_path, &board, &rest), []);
    let late = at(&cat, "Ann");
    assert_eq!(cat.tracks[late].clips[0].start, 48_001);
    beat(&mut cat, 600_000)?;
    assert_eq!(cat.tracks[late].clips[0].start, 57_601);
    assert!(!cat.is_unposted(&[late]));
    // Both change the markers. One of them is first, and the other loses nothing.
    ann.locations[0].name = "Intro".into();
    ben.locations[0].name = "Bridge".into();
    let first = post(&mut ann, &ann_path, &mut hers, MARKERS)?;
    let board = his.read(&shared)?;
    let kept = ben.clone();
    assert_eq!(
        load(&mut ben, &ben_path, &board, &|t| t == MARKERS).len(),
        1
    );
    assert_eq!(ben, kept);
    let second = post(&mut ben, &ben_path, &mut his, MARKERS)?;
    let board = hers.read(&shared)?;
    let markers = &board.tracks[MARKERS];
    assert_eq!(
        (&markers.latest, &markers.lost),
        (&Some(first), &vec![second])
    );
    // A request can be taken back.
    let track = ann.stake(&[1]).unwrap().track.clone();
    let (me, he) = (ann.member().unwrap(), ben.member().unwrap());
    he.send(
        &mut his,
        What::Request {
            track: track.clone(),
        },
    )?;
    assert_eq!(hers.read(&shared)?.tracks[&track].asked.len(), 1);
    he.send(
        &mut his,
        What::Withdraw {
            track: track.clone(),
        },
    )?;
    assert!(hers.read(&shared)?.tracks[&track].asked.is_empty());
    // What only a later version knows is named, and holds back nothing but its track.
    let id = me.send(
        &mut hers,
        What::Release {
            track: track.clone(),
        },
    )?;
    let file = shared.join(POSTS).join(id.file());
    let text = fs::read_to_string(&file)?;
    let text = text.split_once('\n').unwrap().1;
    let text = text.replace("\"release\":{", "\"bounce\":{\"to\":1,");
    fs::write(&file, format!("{}\n{text}", sha256(text.as_bytes())))?;
    me.send(&mut hers, What::Say { text: "on".into() })?;
    let board = Reader::default().read(&shared)?;
    assert_eq!(board.unknown, [(id, "Ann".to_owned())]);
    assert!(board.tracks[&track].unknown && board.held.is_empty());
    assert_eq!(board.said.len(), 1);
    Ok(())
}

#[test]
fn shared_video_follows_content_and_keeps_local_changes() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let folder = dir.path().join("Share");
    create(&folder, "Session", 48000)?;
    let (source, mut ann) = begin(dir.path(), "Ann", &folder)?;
    let (target, mut ben) = begin(dir.path(), "Ben", &folder)?;
    let mut reader = Reader::default();
    let local = parent(&source).join("Private movie.MOV");
    fs::write(&local, b"synthetic movie bytes")?;
    let mut shot = Video {
        name: "Scene".into(),
        clips: vec![],
        offline: true,
        pictures: true,
        others: vec![],
    };
    let timing = video::Timing {
        clock: 25,
        boundaries: vec![0, 1, 3, 4],
    };
    shot.clips.push(Shot {
        media: local.clone(),
        start: 500,
        first: 0,
        count: 3,
        whole: 3,
        pace: [25, 1],
        timing: Some(Arc::new(timing)),
        muted: false,
    });
    let mut mask = shot.clips[0].clone();
    mask.start = 2200;
    mask.count = 1;
    mask.muted = true;
    shot.clips.push(mask);
    let mut secondary = shot.clips[0].clone();
    secondary.start = 200_000;
    shot.others.push(video::Secondary {
        name: "Second lane".into(),
        clips: vec![secondary],
        pictures: false,
    });
    ann.video = Some(Box::new(shot));
    let stake = ann.post_video(&source, None, &mut reader)?;
    ann.set_thing(stake.clone())?;
    let first = stake.base.unwrap();
    let board = reader.read(&folder)?;
    let version = board.version(&first).unwrap().clone();
    assert_eq!(version.media.len(), 1);
    assert!(!serde_json::to_string(&version)?.contains("Private movie"));
    let mut wrong = version.clone();
    if let Some(Thing::Video(Some(track))) = &mut wrong.thing {
        track.clips[0].media = "../other.mov".into();
    }
    assert!(wrong.local_video().is_err());
    let media = folder.join(MEDIA).join(version.media[0].file());
    let mut pool = MediaPool::default();
    let mut corrupt = fs::read(&media)?;
    corrupt[0] ^= 1;
    fs::write(&media, &corrupt)?;
    assert!(
        ann.post_video(&source, Some(first.clone()), &mut reader)
            .is_err()
    );
    assert_eq!(
        reader.read(&folder)?.tracks[VIDEO].latest.as_ref(),
        Some(&first)
    );
    assert_eq!(fs::read(&media)?, corrupt);
    assert!(ben.fetch_track(&target, &version, &mut pool).is_err());
    fs::copy(&local, &media)?;
    let tracks = ben
        .fetch_track(&target, &version, &mut pool)
        .map_err(|e| e.why().to_owned())?;
    let incoming = Arrived {
        id: first.clone(),
        version,
        tracks,
        from: None,
        apart: false,
        over: None,
    };
    assert!(
        ben.load_tracks(vec![incoming], &target, &mut pool)
            .is_empty()
    );
    let imported = ben.video.as_ref().unwrap();
    assert_eq!(imported.clips.len(), 2);
    assert!(imported.offline);
    assert_eq!(imported.others.len(), 1);
    assert_eq!(imported.others[0].clips[0].media, imported.clips[0].media);
    assert_eq!(imported.others[0].clips[0].start, 200_000);
    assert!(ben.end()? > 200_000);
    assert_eq!(imported.at(2300, 48000), None);
    assert_eq!(
        imported.clips[0].timing,
        ann.video.as_ref().unwrap().clips[0].timing
    );
    let copy = video::movie_file(&imported.clips[0].media, &target);
    assert!(copy.starts_with(parent(&target)));
    assert_eq!(fs::read(&local)?, fs::read(&copy)?);
    assert!(!ben.is_thing_unposted(VIDEO));
    ann.video = None;
    let next = ann
        .post_video(&source, Some(first.clone()), &mut reader)?
        .base
        .unwrap();
    let board = reader.read(&folder)?;
    let version = board.version(&next).unwrap().clone();
    ben.video.as_mut().unwrap().clips[0].start += 1;
    let load = |over| Arrived {
        id: next.clone(),
        version: version.clone(),
        tracks: vec![],
        from: Some(first.clone()),
        apart: false,
        over,
    };
    assert_eq!(
        ben.load_tracks(vec![load(None)], &target, &mut pool).len(),
        1
    );
    let over = ben.seen_digest(VIDEO)?;
    assert!(
        ben.load_tracks(vec![load(Some(over))], &target, &mut pool)
            .is_empty()
    );
    assert!(ben.video.is_none() && copy.is_file() && media.is_file());
    Ok(())
}
