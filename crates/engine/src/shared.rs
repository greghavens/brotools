//! A session that several people work on by way of a folder they all have. Everything in
//! that folder is written once and never changed: posts, each a file of its own with a
//! name that only its author gives, and recordings named by what they hold. Whoever has
//! the same posts comes to the same result, in whatever order they arrived.
use super::{assets::references, *};
use groups::Numbers;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    hash::{BuildHasher, RandomState},
    io::{Read, Write},
    time::SystemTime,
};

const FORMAT: u32 = 1;
const ROOT: &str = "Shared Session.json";
const POSTS: &str = "Posts";
const MEDIA: &str = "Media";
/// Recordings that were loaded, beside the session.
const LOADED: &str = "Shared Audio";
/// Bytes of a post, posts in a folder, tracks and recordings in a post.
const LONGEST: u64 = 1 << 26;
const MOST: usize = 100_000;
const LANES: usize = 64;
const FILES: usize = 10_000;
/// Letters of a name and of what is said.
const NAME: usize = 60;
const TEXT: usize = 500;
/// No clock that is counted by hand gets here.
const LATEST: u64 = 1 << 53;
const ENDS: [&str; 5] = ["wav", "bwf", "aif", "aiff", "aifc"];

/// Who this is in a shared session, and where that is. It is saved with the session.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Member {
    pub folder: PathBuf,
    pub id: String,
    pub name: String,
}
/// Which shared track this is, and the post that it was like last.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Stake {
    pub track: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<PostId>,
    /// Of the track as it was then, in this session.
    digest: String,
}
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
#[serde(deny_unknown_fields)]
pub struct PostId {
    pub author: String,
    /// Each author counts from 1, so that one that is missing is noticed.
    pub number: u64,
}
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Post {
    format: u32,
    pub id: PostId,
    /// The name its author had then.
    pub name: String,
    /// Later than all posts that its author knew.
    clock: u64,
    /// Seconds, for the eye alone.
    pub time: u64,
    pub what: What,
}
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub enum What {
    Join,
    /// Counts if nobody owns the track, or if it is seized.
    Take {
        track: String,
        seize: bool,
    },
    Release {
        track: String,
    },
    Request {
        track: String,
    },
    Track(Box<Version>),
    Say {
        text: String,
    },
}
/// All of one track, with its playlists and both sides of a pair.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Version {
    pub track: String,
    pub name: String,
    /// The post that it was made from.
    pub base: Option<PostId>,
    tracks: Vec<Track>,
    media: Vec<Media>,
}
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Media {
    sha256: String,
    end: String,
    bytes: u64,
}
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Root {
    format: u32,
    pub name: String,
    pub sample_rate: u32,
}
/// What the posts say of a track, for everybody who has them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Standing {
    pub name: String,
    pub owner: Option<String>,
    /// Who would like to own it.
    pub asked: Vec<String>,
    pub latest: Option<PostId>,
    /// Posts that came to nothing, as another one was first. They are all still there.
    pub lost: Vec<PostId>,
    /// Recordings of the latest one that are not here yet.
    pub missing: usize,
}
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Board {
    pub people: BTreeMap<String, String>,
    pub tracks: BTreeMap<String, Standing>,
    /// Name, time and text.
    pub said: Vec<(String, u64, String)>,
    /// Takes that came to nothing: who, and of which track.
    pub refused: Vec<(PostId, String)>,
    /// What has not arrived whole, in words.
    pub waits: Vec<String>,
    pub posts: BTreeMap<PostId, Arc<Post>>,
    clock: u64,
}

fn fresh_id() -> String {
    let word = || format!("{:016x}", RandomState::new().hash_one(SystemTime::now()));
    word() + &word()
}
fn is_hex(text: &str, long: usize) -> bool {
    let plain = |b: u8| b.is_ascii_digit() || (b'a'..=b'f').contains(&b);
    text.len() == long && text.bytes().all(plain)
}
/// One line of a name, as far as it is shown.
fn plain(text: &str, most: usize) -> String {
    let kept = text.chars().filter(|c| !c.is_control()).take(most);
    kept.collect::<String>().trim().to_owned()
}
/// Writes a whole file and gives it its name, unless there is one of that name.
fn put(folder: &Path, name: &str, write: impl FnOnce(&mut File) -> Result<()>) -> Result<bool> {
    let mut new = tempfile::Builder::new();
    new.prefix(".brotools-");
    #[cfg(unix)]
    let all = {
        use std::os::unix::fs::PermissionsExt;
        // The others are to read it, as far as the folder allows that.
        fs::Permissions::from_mode(0o666)
    };
    #[cfg(unix)]
    new.permissions(all);
    let mut file = new.tempfile_in(folder)?;
    write(file.as_file_mut())?;
    file.as_file().sync_all()?;
    match file.persist_noclobber(folder.join(name)) {
        Ok(_) => Ok(true),
        Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(e) => Err(format!("{}: {}", folder.join(name).display(), e.error).into()),
    }
}
impl Media {
    fn file(&self) -> String {
        format!("{}.{}", self.sha256, self.end)
    }
    fn valid(&self) -> bool {
        is_hex(&self.sha256, 64) && ENDS.contains(&self.end.as_str())
    }
}
impl PostId {
    fn file(&self) -> String {
        format!("{}-{:08}.json", self.author, self.number)
    }
    fn read(name: &str) -> Option<Self> {
        let (author, number) = name.strip_suffix(".json")?.split_once('-')?;
        let id = Self {
            author: author.into(),
            number: number.parse().ok().filter(|n| *n > 0)?,
        };
        (is_hex(author, 32) && id.file() == name).then_some(id)
    }
}
impl What {
    fn track(&self) -> Option<&str> {
        match self {
            Self::Take { track, .. } | Self::Release { track } | Self::Request { track } => {
                Some(track)
            }
            Self::Track(version) => Some(&version.track),
            Self::Join | Self::Say { .. } => None,
        }
    }
}
impl Post {
    /// The hash in the first line tells whether all of it has arrived.
    fn read(path: &Path, id: &PostId) -> Result<Self> {
        let mut bytes = Vec::new();
        File::open(path)?
            .take(LONGEST + 66)
            .read_to_end(&mut bytes)?;
        let whole = bytes.len() as u64 <= LONGEST + 65;
        let (hash, own) = bytes.split_at_checked(65).ok_or("it is not whole")?;
        if !whole || hash[64] != b'\n' || sha256(own).as_bytes() != &hash[..64] {
            return Err("it is not whole".into());
        }
        // Another version of the program can say more, but what it is stays the same.
        let known: serde_json::Value = serde_json::from_slice(own)?;
        if known["format"] != FORMAT {
            return Err("it was made by another version of Bro Tools".into());
        }
        let post: Self = serde_json::from_value(known)?;
        let track = post.what.track().is_none_or(|t| is_hex(t, 32));
        let fits = match &post.what {
            What::Track(v) => {
                let count = (1..=LANES).contains(&v.tracks.len()) && v.media.len() <= FILES;
                count && v.media.iter().all(Media::valid)
            }
            _ => true,
        };
        if post.id != *id || post.clock >= LATEST || !track || !fits {
            return Err("it is damaged".into());
        }
        Ok(post)
    }
}
/// A session with nothing in it, for the tracks of a shared one.
pub fn blank(sample_rate: u32) -> Session {
    Session {
        locations: vec![],
        minimum_frames: None,
        version: 1,
        sample_rate,
        tracks: vec![],
        grouping: Default::default(),
        timecode: Default::default(),
        pan_depth: Default::default(),
        bit_depth: Depth::Int24,
        song: None,
        bar_offset: 0,
        split_stereo: false,
        container: Default::default(),
        outputs: vec![],
        loose: vec![],
    }
}
/// Makes the folder for a session, in which there is nothing yet.
pub fn create(folder: &Path, name: &str, sample_rate: u32) -> Result<()> {
    fs::create_dir(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    fs::create_dir(folder.join(POSTS))?;
    fs::create_dir(folder.join(MEDIA))?;
    let root = Root {
        format: FORMAT,
        name: plain(name, NAME),
        sample_rate,
    };
    let text = serde_json::to_vec_pretty(&root)?;
    put(folder, ROOT, |f| Ok(f.write_all(&text)?)).map(drop)
}
pub fn root(folder: &Path) -> Result<Root> {
    let mut text = String::new();
    let file = File::open(folder.join(ROOT));
    let file = file.map_err(|_| "there is no shared session in this folder")?;
    file.take(1 << 16).read_to_string(&mut text)?;
    let root: Root = serde_json::from_str(&text)?;
    match root.format == FORMAT {
        true => Ok(root),
        false => Err("this session was shared by another version of Bro Tools".into()),
    }
}
impl Member {
    pub fn new(folder: PathBuf, name: &str) -> Result<Self> {
        let name = plain(name, NAME);
        if name.is_empty() {
            return Err("type your name first".into());
        }
        let id = fresh_id();
        Ok(Self { folder, id, name })
    }
    /// Puts a post among the others. The one that was read last says what this one
    /// follows.
    pub fn send(&self, reader: &mut Reader, what: What) -> Result<PostId> {
        let what = match what {
            What::Say { text } => What::Say {
                text: plain(&text, TEXT),
            },
            what => what,
        };
        // Another copy of this session can have posted under the same number.
        for _ in 0..8 {
            let board = reader.read(&self.folder)?;
            let own = reader.known.keys().filter(|p| p.author == self.id);
            let id = PostId {
                author: self.id.clone(),
                number: own.map(|p| p.number).max().unwrap_or(0) + 1,
            };
            let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
            let post = Post {
                format: FORMAT,
                id: id.clone(),
                name: self.name.clone(),
                clock: board.clock + 1,
                time: now.map_or(0, |n| n.as_secs()),
                what: what.clone(),
            };
            let text = serde_json::to_vec(&post)?;
            if text.len() as u64 > LONGEST {
                return Err("this track holds too much to be posted".into());
            }
            let hash = sha256(&text);
            let write = |f: &mut File| {
                f.write_all(format!("{hash}\n").as_bytes())?;
                Ok(f.write_all(&text)?)
            };
            if put(&self.folder.join(POSTS), &id.file(), write)? {
                return Ok(id);
            }
        }
        Err("another copy of this session posts all the time".into())
    }
}
/// Reads a folder again and again. Posts never change, so each is read once.
#[derive(Default)]
pub struct Reader {
    known: BTreeMap<PostId, Option<Arc<Post>>>,
    /// Recordings that were here whole, by size.
    here: BTreeSet<String>,
}
impl Reader {
    pub fn read(&mut self, folder: &Path) -> Result<Board> {
        root(folder)?;
        let mut waits = Vec::new();
        let mut there = BTreeSet::new();
        for file in fs::read_dir(folder.join(POSTS))? {
            let name = file?.file_name();
            let Some(id) = name.to_str().and_then(PostId::read) else {
                continue;
            };
            if there.len() == MOST {
                return Err("there are too many posts in this folder".into());
            }
            there.insert(id);
        }
        for id in &there {
            if !matches!(self.known.get(id), Some(Some(_))) {
                let read = Post::read(&folder.join(POSTS).join(id.file()), id);
                if let Err(e) = &read {
                    waits.push(format!("{}: {e}", id.file()));
                }
                self.known.insert(id.clone(), read.ok().map(Arc::new));
            }
        }
        self.known.retain(|id, _| there.contains(id));
        let mut board = self.settle(&mut waits);
        board.waits = waits;
        for standing in board.tracks.values_mut() {
            let latest = standing.latest.as_ref().and_then(|l| board.posts.get(l));
            let Some(What::Track(version)) = latest.map(|p| &p.what) else {
                continue;
            };
            for media in &version.media {
                let file = media.file();
                if self.here.contains(&file) {
                    continue;
                }
                let size = folder.join(MEDIA).join(&file).metadata();
                match size.is_ok_and(|m| m.len() == media.bytes) {
                    true => _ = self.here.insert(file),
                    false => standing.missing += 1,
                }
            }
            if standing.missing > 0 {
                let (name, count) = (&standing.name, standing.missing);
                board
                    .waits
                    .push(format!("{name}: {count} recordings are not here yet"));
            }
        }
        Ok(board)
    }
    /// Goes through all posts in the one order that everybody has.
    fn settle(&self, waits: &mut Vec<String>) -> Board {
        let mut board = Board::default();
        // What lies behind a gap has to wait for what is missing.
        let mut next = BTreeMap::<&str, u64>::new();
        let mut whole = Vec::new();
        for (id, post) in &self.known {
            let next = next.entry(&id.author).or_insert(1);
            match post {
                Some(post) if *next == id.number => {
                    *next += 1;
                    whole.push(post);
                }
                _ if *next < id.number || post.is_none() => {
                    if *next < id.number && *next != u64::MAX {
                        let name = PostId {
                            author: id.author.clone(),
                            number: *next,
                        };
                        waits.push(format!("{}: it has not arrived yet", name.file()));
                    }
                    *next = u64::MAX;
                }
                _ => {}
            }
        }
        whole.sort_by_key(|p| (p.clock, &p.id));
        let all = whole.iter().map(|p| &p.id).collect::<BTreeSet<_>>();
        for post in &whole {
            let (id, author) = (&post.id, &post.id.author);
            board.clock = board.clock.max(post.clock);
            board.people.insert(author.clone(), plain(&post.name, NAME));
            if let What::Say { text } = &post.what {
                let name = plain(&post.name, NAME);
                board.said.push((name, post.time, plain(text, TEXT)));
            }
            let Some(track) = post.what.track() else {
                continue;
            };
            let own = board.tracks.entry(track.to_owned()).or_default();
            let mine = own.owner.as_ref().is_none_or(|o| o == author);
            match &post.what {
                What::Take { seize, .. } if mine || *seize => {
                    own.owner = Some(author.clone());
                    own.asked.retain(|a| a != author);
                }
                What::Take { .. } => board.refused.push((id.clone(), track.into())),
                What::Release { .. } if mine => own.owner = None,
                What::Request { .. } if !own.asked.contains(author) => {
                    own.asked.push(author.clone());
                }
                What::Track(version) => {
                    if let Some(base) = version.base.as_ref().filter(|b| !all.contains(b)) {
                        let name = plain(&version.name, NAME);
                        waits.push(format!("{name}: it follows {}", base.file()));
                        continue;
                    }
                    if mine && version.base == own.latest {
                        own.latest = Some(id.clone());
                        own.name = plain(&version.name, NAME);
                    } else {
                        own.lost.push(id.clone());
                    }
                }
                _ => {}
            }
        }
        // Someone can have asked for a track that nobody ever posted.
        board.tracks.retain(|_, t| t.latest.is_some());
        board.posts = whole.iter().map(|p| (p.id.clone(), (*p).clone())).collect();
        board
    }
}
impl Board {
    pub fn version(&self, id: &PostId) -> Option<&Version> {
        match &self.posts.get(id)?.what {
            What::Track(version) => Some(version),
            _ => None,
        }
    }
    pub fn name_of(&self, author: &str) -> &str {
        self.people.get(author).map_or("?", String::as_str)
    }
}

/// A track as others get it, without what is a matter of one session or one computer.
fn bare(track: &Track) -> Track {
    let mut out = track.clone();
    (out.origin, out.input) = (None, None);
    if let Some(take) = &mut out.take {
        take.group = 1;
    }
    let props = &mut out.props;
    (props.within, props.shared, props.hidden) = (None, None, false);
    (props.listen, props.input_only) = Default::default();
    props.groups.clear();
    props.over.clear();
    if let Some(midi) = &mut out.midi
        && midi.events.iter().any(tracks::conducts)
    {
        let own = midi.events.iter().filter(|e| !tracks::conducts(e));
        midi.events = Arc::new(own.cloned().collect());
    }
    out
}
impl Session {
    pub fn member(&self) -> Option<&Member> {
        self.grouping.shared.as_ref()
    }
    pub fn set_member(&mut self, member: Option<Member>) {
        self.grouping.shared = member;
    }
    /// A track with its other side and its playlists.
    pub fn shared_unit(&self, track: usize) -> Vec<usize> {
        let group = self.tracks[track].take.map(|t| t.group);
        let all = 0..self.tracks.len();
        let all = all.filter(|&i| {
            let own = self.tracks[i].take.map(|t| t.group);
            i == track || group.is_some() && own == group
        });
        all.collect()
    }
    /// The tracks here that are shared, by the name they have for everybody. A copy of
    /// one is a track of its own.
    pub fn shared_tracks(&self) -> BTreeMap<String, Vec<usize>> {
        let mut out = BTreeMap::new();
        for (i, t) in self.tracks.iter().enumerate() {
            if let Some(stake) = &t.props.shared {
                let unit = || self.shared_unit(i);
                out.entry(stake.track.clone()).or_insert_with(unit);
            }
        }
        out
    }
    fn unit_digest(&self, unit: &[usize]) -> Result<String> {
        let all = unit.iter().map(|&i| bare(&self.tracks[i]));
        Ok(sha256(&serde_json::to_vec(&all.collect::<Vec<_>>())?))
    }
    pub fn stake(&self, unit: &[usize]) -> Option<&Stake> {
        let mut all = unit.iter().filter_map(|&i| self.tracks.get(i));
        all.find_map(|t| t.props.shared.as_deref())
    }
    /// Whether these tracks are not as they were when they were posted or loaded last.
    pub fn is_unposted(&self, unit: &[usize]) -> bool {
        let now = self.unit_digest(unit).ok();
        self.stake(unit)
            .is_none_or(|s| now.as_ref() != Some(&s.digest))
    }
    fn set_stake(&mut self, unit: &[usize], track: &str, base: Option<PostId>) -> Result<()> {
        let stake = Stake {
            track: track.into(),
            base,
            digest: self.unit_digest(unit)?,
        };
        for &i in unit {
            self.tracks[i].props.shared = Some(Box::new(stake.clone()));
        }
        Ok(())
    }
    /// Copies the recordings of a track to the others and posts it. Over which post is
    /// up to whoever calls this. Takes its time, so it is for a thread of its own and
    /// for a copy of the session. `noted` does the rest on the session itself.
    pub fn post_track(
        &self,
        project: &Path,
        unit: &[usize],
        base: Option<PostId>,
        reader: &mut Reader,
    ) -> Result<(String, PostId)> {
        let member = self.member().ok_or("this session is not shared")?;
        let first = &self.tracks[*unit.first().ok_or("choose a track")?];
        if matches!(first.kind(), Kind::Folder | Kind::RoutingFolder | Kind::Vca) {
            return Err(format!(
                "{} is a folder or a VCA master and is not shared",
                first.name
            )
            .into());
        }
        let mut lone = self.clone();
        lone.tracks = unit.iter().map(|&i| bare(&self.tracks[i])).collect();
        lone.loose.clear();
        let mut media = BTreeMap::<String, Media>::new();
        let mut done = BTreeMap::<PathBuf, String>::new();
        let folder = member.folder.join(MEDIA);
        for (file, hash) in references(&mut lone) {
            // Clips of notes have no recording.
            if file.as_os_str().is_empty() {
                continue;
            }
            let name = match done.get(file) {
                Some(name) => name.clone(),
                None => {
                    let full = parent(project).join(&*file);
                    let one = give(&full, hash.as_deref(), &folder)?;
                    let name = one.file();
                    media.insert(name.clone(), one);
                    done.insert(file.clone(), name.clone());
                    name
                }
            };
            *hash = Some(media[&name].sha256.clone());
            *file = name.into();
        }
        if media.len() > FILES || lone.tracks.len() > LANES {
            return Err(format!("{} holds too much to be posted", first.name).into());
        }
        let stake = self.stake(unit);
        let track = stake.map_or_else(fresh_id, |s| s.track.clone());
        let version = Version {
            track: track.clone(),
            name: plain(&first.name, NAME),
            base,
            tracks: lone.tracks,
            media: media.into_values().collect(),
        };
        let id = member.send(reader, What::Track(Box::new(version)))?;
        Ok((track, id))
    }
    /// The tracks of `then` have been posted like this. What was edited since is not.
    pub fn note_posted(
        &mut self,
        then: &Self,
        unit: &[usize],
        track: &str,
        id: &PostId,
    ) -> Result<()> {
        let digest = then.unit_digest(unit)?;
        let first = &then.tracks[*unit.first().ok_or("choose a track")?];
        let Some(i) = self.tracks.iter().position(|t| t.is(first)) else {
            return Ok(());
        };
        let own = self.shared_unit(i);
        self.set_stake(&own, track, Some(id.clone()))?;
        for i in own {
            if let Some(stake) = &mut self.tracks[i].props.shared {
                stake.digest.clone_from(&digest);
            }
        }
        Ok(())
    }
    /// Copies the recordings of a post beside this session, and checks them. For a thread
    /// of its own.
    pub fn fetch_track(&self, project: &Path, version: &Version) -> Result<Vec<Track>> {
        let member = self.member().ok_or("this session is not shared")?;
        let folder = parent(project).join(LOADED);
        fs::create_dir_all(&folder)?;
        let mut lone = self.clone();
        lone.loose.clear();
        lone.tracks.clone_from(&version.tracks);
        let mut known = BTreeMap::new();
        for media in &version.media {
            let name = media.file();
            let to = folder.join(&name);
            if !to.exists() {
                let from = member.folder.join(MEDIA).join(&name);
                put(&folder, &name, |f| copied(&from, media, f))?;
            }
            copied(&to, media, &mut std::io::sink())?;
            known.insert(PathBuf::from(&name), media);
        }
        for (file, hash) in references(&mut lone) {
            if file.as_os_str().is_empty() {
                continue;
            }
            // Nothing but what came along can be named.
            let media = known.get(file).ok_or("this post is damaged")?;
            *hash = Some(media.sha256.clone());
            *file = Path::new(LOADED).join(&*file);
        }
        Ok(lone.tracks)
    }
    /// Puts what `fetch_track` returned in the place of the track, which has nothing
    /// that was not posted. `apart` makes a track of its own that is not shared.
    pub fn put_track(
        &mut self,
        id: &PostId,
        version: &Version,
        mut new: Vec<Track>,
        apart: bool,
    ) -> Result<()> {
        let mut all = self.shared_tracks();
        let old = all.remove(&version.track).filter(|_| !apart);
        let old = old.unwrap_or_default();
        if !old.is_empty() && self.is_unposted(&old) {
            let name = &self.tracks[old[0]].name;
            return Err(format!("{name} has changes that are not posted, so it stays").into());
        }
        let odd = |t: &Track| {
            let kind = matches!(t.kind(), Kind::Audio | Kind::Instrument | Kind::Auxiliary);
            !kind || t.props.shared.is_some() || t.props.within.is_some()
        };
        if new.iter().any(odd) {
            return Err("this post is damaged".into());
        }
        self.staged(|doc| {
            let had = old
                .iter()
                .map(|&i| doc.tracks[i].clone())
                .collect::<Vec<_>>();
            let first = had.first();
            let groups = doc.tracks.iter().filter_map(|t| t.take).map(|t| t.group);
            let free = groups
                .max()
                .unwrap_or(0)
                .checked_add(1)
                .ok_or("too many takes")?;
            let group = first.and_then(|t| t.take).map_or(free, |t| t.group);
            let ppq = doc.ppq();
            let mut stamp = doc.free_stamp()?;
            let mut numbers = Numbers::new(doc);
            for t in &mut new {
                let place = |t: &Track| t.take.map(|t| (t.lane, t.side));
                let was = had.iter().find(|o| place(o) == place(t));
                if let Some(take) = &mut t.take {
                    take.group = group;
                }
                t.restamp(&mut stamp)?;
                numbers.renew(&mut t.clips)?;
                if let Some(was) = was {
                    (t.origin, t.input) = (was.origin, was.input);
                    t.props.mark = was.props.mark;
                    t.props.listen.clone_from(&was.props.listen);
                    t.props.input_only = was.props.input_only;
                }
                if let Some(first) = first {
                    t.props.within = first.props.within;
                    t.props.hidden = first.props.hidden;
                    t.props.groups.clone_from(&first.props.groups);
                }
                let own = was.and_then(|w| w.midi.as_ref());
                if let Some(midi) = &mut t.midi {
                    if ppq.is_some_and(|ppq| ppq != midi.ppq) {
                        return Err(format!("{} counts its ticks in another way", t.name).into());
                    }
                    midi.format = 1;
                    let own = own.iter().flat_map(|m| m.events.iter());
                    let own = own
                        .filter(|e| tracks::conducts(e))
                        .cloned()
                        .collect::<Vec<_>>();
                    if !own.is_empty() {
                        let mut events = midi.events.to_vec();
                        let end = events.pop().ok_or("this post is damaged")?;
                        events.extend(own);
                        events.sort_by_key(|e| e.tick);
                        let tick = events.last().map_or(0, |e| e.tick).max(end.tick);
                        events.push(midi::Event { tick, ..end });
                        midi.events = Arc::new(events);
                    }
                }
                if apart {
                    t.name = format!("{} (posted)", t.name);
                }
            }
            if new.iter().any(|t| t.midi.is_some()) {
                let all = doc.tracks.iter_mut().filter_map(|t| t.midi.as_mut());
                all.for_each(|m| m.format = 1);
            }
            for &i in old.iter().rev() {
                doc.tracks.remove(i);
            }
            let at = old.first().copied().unwrap_or(doc.tracks.len());
            let count = new.len();
            doc.tracks.splice(at..at, new);
            let names = doc.tracks.iter().filter(|t| t.routing.auxiliary);
            let names = names
                .map(|t| &t.name)
                .chain(doc.outputs.iter().map(|o| &o.name));
            let names = names.collect::<BTreeSet<_>>();
            for t in &doc.tracks[at..at + count] {
                let buses = t.routing.sends.iter().map(|s| &s.bus);
                let mut buses = buses.chain(&t.routing.output);
                if let Some(bus) = buses.find(|b| !names.contains(b)) {
                    return Err(format!("{} needs the bus {bus}, which is not here", t.name).into());
                }
            }
            let unit = (at..at + count).collect::<Vec<_>>();
            if !apart {
                doc.set_stake(&unit, &version.track, Some(id.clone()))?;
            }
            doc.check_mix()
        })
    }
}
/// The whole of a recording, which has to be the one that was posted.
fn copied(from: &Path, media: &Media, to: &mut impl Write) -> Result<()> {
    let size = from
        .metadata()
        .map_err(|e| format!("{}: {e}", from.display()))?;
    if size.len() != media.bytes || assets::transfer(from, to)? != media.sha256 {
        return Err(format!("{} has not arrived whole", from.display()).into());
    }
    Ok(())
}
/// Copies a recording to the others, unless they have it already.
fn give(from: &Path, known: Option<&str>, folder: &Path) -> Result<Media> {
    let end = from
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default();
    let end = end.to_lowercase();
    let end = ENDS.iter().find(|e| **e == end).unwrap_or(&"wav");
    let sha256 = file_sha256(from)?;
    if known.is_some_and(|k| k != sha256) {
        return Err(format!("{} is not the recording it was", from.display()).into());
    }
    let media = Media {
        sha256,
        end: (*end).to_owned(),
        bytes: from.metadata()?.len(),
    };
    if !folder.join(media.file()).exists() {
        put(folder, &media.file(), |f| copied(from, &media, f))?;
    }
    copied(&folder.join(media.file()), &media, &mut std::io::sink())?;
    Ok(media)
}

#[cfg(test)]
#[path = "shared_tests.rs"]
mod tests;
