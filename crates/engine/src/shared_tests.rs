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
        let (track, id) = doc.post_track(path, &unit, base, reader)?;
        doc.note_posted(&then, &unit, &track, &id)?;
        Ok(id)
    };
    let first = post(&mut ann, &ann_path, &mut hers)?;
    assert!(!ann.is_unposted(&[0]));
    let board = his.read(&shared)?;
    let track = board.tracks.keys().next().unwrap().clone();
    let load = |doc: &mut Session, path: &Path, board: &Board, id: &PostId, apart| -> Result<()> {
        let version = board.version(id).ok_or("no such post")?.clone();
        let tracks = doc
            .fetch_track(path, &version)
            .map_err(|e| e.why().to_owned())?;
        let unit = doc.shared_tracks().remove(&version.track);
        let from = unit.and_then(|u| doc.stake(&u)?.base.clone());
        let one = Arrived {
            id: id.clone(),
            version,
            tracks,
            from,
            apart,
        };
        match doc.load_tracks(vec![one]).pop() {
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
    let (_, late) = ben.post_track(&ben_path, &unit, Some(first), &mut his)?;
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
    assert!(ben.fetch_track(&ben_path, &version).is_err());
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
    let (track, _) = ann.post_track(&path, &[0], None, &mut hers)?;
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
