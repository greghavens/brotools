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
/// No more is written, so that several who post at once do not get past what is read.
const FULL: usize = MOST - 1_000;
/// Bytes of all posts together.
const ALL: u64 = 1 << 30;
/// No clock that is counted by hand gets here.
const LATEST: u64 = 1 << 53;
/// How far a clock can be ahead of the number of posts. Each post moves it on by one, so
/// this is room for posts that are gone.
const AHEAD: u64 = 1_000;
const LANES: usize = 64;
const FILES: usize = 10_000;
/// Letters of a name and of what is said.
const NAME: usize = 60;
const TEXT: usize = 500;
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
    /// The others go on without this post, which is lost. It never counts again.
    Without {
        post: PostId,
    },
    /// The session of this one is not shared any more.
    Leave,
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
impl Stake {
    /// The post that it was like is lost, so what is here has to be posted again.
    pub fn lose(&mut self) {
        self.base = None;
        self.digest.clear();
    }
}
/// A post that was fetched, on its way into the session.
#[derive(Debug, Clone)]
pub struct Arrived {
    pub id: PostId,
    pub version: Version,
    pub tracks: Vec<Track>,
    /// What the track here was like when this was asked for.
    pub from: Option<PostId>,
    /// It becomes a track of its own that is not shared.
    pub apart: bool,
}
/// Why something was not loaded.
#[derive(Debug, Clone, PartialEq)]
pub enum Refused {
    /// That can pass by itself.
    Later(String),
    Never(String),
}
impl Refused {
    pub fn why(&self) -> &str {
        match self {
            Self::Later(why) | Self::Never(why) => why,
        }
    }
}
/// What the posts say of a track, for everybody who has them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Standing {
    pub name: String,
    pub owner: Option<String>,
    /// Who would like to own it.
    pub asked: Vec<String>,
    pub latest: Option<PostId>,
    /// All that were the latest in their turn. One that still waits is in neither list.
    pub won: BTreeSet<PostId>,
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
    /// The first post of each author that what comes behind it waits for, and why.
    pub held: Vec<(PostId, String)>,
    /// Posts that everybody goes on without, and who said so.
    pub without: BTreeMap<PostId, String>,
    /// Those who have left.
    pub left: BTreeSet<String>,
    pub posts: BTreeMap<PostId, Arc<Post>>,
}

fn fresh_id() -> String {
    let word = || format!("{:016x}", RandomState::new().hash_one(SystemTime::now()));
    word() + &word()
}
/// Whether a file is called by the hash of what it holds.
pub(super) fn is_hash(stem: &str) -> bool {
    is_hex(stem, 64)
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
/// The size of a plain file. Nothing else is opened, and no link is followed.
fn size(path: &Path) -> Result<u64> {
    let meta = path.symlink_metadata();
    let meta = meta.map_err(|e| format!("{}: {e}", path.display()))?;
    match meta.file_type().is_file() {
        true => Ok(meta.len()),
        false => Err(format!("{} is no plain file", path.display()).into()),
    }
}
/// One of the two folders inside, which has to be one.
fn inside(folder: &Path, name: &str) -> Result<PathBuf> {
    let path = folder.join(name);
    match path.symlink_metadata()?.file_type().is_dir() {
        true => Ok(path),
        false => Err(format!("{} is no folder", path.display()).into()),
    }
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
    pub fn file(&self) -> String {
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
            Self::Join | Self::Say { .. } | Self::Without { .. } | Self::Leave => None,
        }
    }
}
impl Post {
    /// The hash in the first line tells whether all of it has arrived.
    fn read(path: &Path, id: &PostId) -> Result<Self> {
        const FIRST: u64 = 65;
        let long = size(path)?;
        if !(FIRST..=LONGEST + FIRST).contains(&long) {
            return Err("it is not whole".into());
        }
        let mut bytes = Vec::with_capacity(long as usize);
        File::open(path)?.take(long).read_to_end(&mut bytes)?;
        let (hash, own) = bytes.split_at_checked(65).ok_or("it is not whole")?;
        if hash[64] != b'\n' || sha256(own).as_bytes() != &hash[..64] {
            return Err("it is not whole".into());
        }
        Self::parse(own, id)
    }
    /// The one check of what is read, and of what is about to be written.
    fn parse(own: &[u8], id: &PostId) -> Result<Self> {
        #[derive(Deserialize)]
        struct Head {
            format: u32,
        }
        if own.len() as u64 > LONGEST {
            return Err("it holds too much".into());
        }
        // Another version of the program can say more, but that it is one stays.
        if serde_json::from_slice::<Head>(own)?.format != FORMAT {
            return Err("it was made by another version of Bro Tools".into());
        }
        let post: Self = serde_json::from_slice(own)?;
        match post.id == *id && post.clock < LATEST && post.valid() {
            true => Ok(post),
            false => Err("it holds what no post can, as a name that is too long".into()),
        }
    }
    /// What the engine itself does not check later on.
    fn valid(&self) -> bool {
        let track = self.what.track().is_none_or(|t| is_hex(t, 32));
        let id = |id: &PostId| is_hex(&id.author, 32) && id.number > 0;
        let version = match &self.what {
            What::Track(version) => version,
            What::Without { post } => return id(post),
            _ => return track,
        };
        let count = (1..=LANES).contains(&version.tracks.len()) && version.media.len() <= FILES;
        let base = version.base.as_ref().is_none_or(id);
        let kind = |t: &Track| matches!(t.kind(), Kind::Audio | Kind::Instrument | Kind::Auxiliary);
        let own = |t: &Track| {
            let props = &t.props;
            let bare = props.shared.is_none() && props.within.is_none() && props.groups.is_empty();
            let clips = t
                .clips
                .iter()
                .chain(t.frozen.iter().flat_map(|f| f.every()));
            let names = clips.filter_map(|c| c.props.name.as_ref());
            let names = names.chain([&t.name]).all(|n| n.len() <= 1_000);
            kind(t) && bare && names && t.origin.is_none()
        };
        let lane = |t: &Track| t.take.map_or((0, 0), |t| (t.lane, t.side));
        let lanes = version.tracks.iter().map(lane).collect::<BTreeSet<_>>();
        // The lanes are of one track, and each is there once.
        let one = lanes.len() == version.tracks.len() && lanes.iter().any(|l| l.0 == 0);
        let media = version.media.iter().all(Media::valid);
        track && count && base && one && media && version.tracks.iter().all(own)
    }
}
/// A session with nothing in it, for the tracks of a shared one.
pub fn blank(sample_rate: u32) -> Session {
    Session {
        video: Default::default(),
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
    let path = folder.join(ROOT);
    size(&path).map_err(|_| "there is no shared session in this folder")?;
    let file = File::open(path)?;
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
            if reader.known.len() >= FULL {
                return Err("this folder is full. Share the session anew".into());
            }
            // What comes next has to follow all that this one has said before.
            let mut held = board.held.iter().filter(|h| h.0.author == self.id);
            let gives_up = matches!(what, What::Without { .. });
            if let Some((id, _)) = held.next().filter(|_| !gives_up) {
                let name = id.file();
                return Err(format!(
                    "your own post {name} is not here whole yet. Go on without it if it is lost"
                )
                .into());
            }
            let own = reader.known.keys().chain(board.without.keys());
            let own = own.filter(|p| p.author == self.id).map(|p| p.number);
            let id = PostId {
                author: self.id.clone(),
                number: own.max().unwrap_or(0) + 1,
            };
            let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
            let post = Post {
                format: FORMAT,
                id: id.clone(),
                name: self.name.clone(),
                clock: reader.clock(&board.without) + 1,
                time: now.map_or(0, |n| n.as_secs()),
                what: what.clone(),
            };
            let text = serde_json::to_vec(&post)?;
            Post::parse(&text, &id).map_err(|e| format!("this cannot be posted: {e}"))?;
            // With room for what others post at the same time.
            let all = reader.sizes.values().sum::<u64>() + text.len() as u64;
            if all > ALL - 4 * LONGEST {
                return Err("this folder is full. Share the session anew".into());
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
    /// Bytes of the posts that were read.
    sizes: BTreeMap<PostId, u64>,
}
impl Reader {
    /// What everybody goes on without, and who said so. That counts by itself, whatever
    /// else its author waits for, or two could wait for each other. One that was given up
    /// itself gives up nothing, also if it arrives after all.
    fn without(&self) -> BTreeMap<PostId, String> {
        let all = self.known.values().flatten();
        let all = all.filter_map(|p| match &p.what {
            What::Without { post: lost } => Some((&p.id, lost)),
            _ => None,
        });
        let all = all.collect::<BTreeMap<_, _>>();
        // How many that may still count are against each of them.
        let mut against = BTreeMap::<_, usize>::new();
        for lost in all.values().filter(|lost| all.contains_key(*lost)) {
            *against.entry(*lost).or_default() += 1;
        }
        let mut open = all.keys().copied().collect::<BTreeSet<_>>();
        let free = open.iter().filter(|id| !against.contains_key(*id));
        let mut free = free.copied().collect::<Vec<_>>();
        let mut count = BTreeSet::new();
        // If they are all against each other, the first in their order counts.
        while let Some(id) = free.pop().or_else(|| open.first().copied()) {
            if !open.remove(id) {
                continue;
            }
            count.insert(id);
            let lost = all[id];
            if !open.remove(lost) {
                continue;
            }
            let left = against.get_mut(all[lost]);
            if let Some(left) = left {
                *left -= 1;
                if *left == 0 {
                    free.push(all[lost]);
                }
            }
        }
        let mut out = BTreeMap::new();
        for id in count {
            let who = || id.author.clone();
            out.entry(all[id].clone()).or_insert_with(who);
        }
        out
    }
    /// The latest of all that can be seen, also of those that have to wait, but of none
    /// that is out of reach or given up.
    fn clock(&self, without: &BTreeMap<PostId, String>) -> u64 {
        let all = self
            .known
            .iter()
            .filter(|(id, _)| !without.contains_key(id));
        let all = all.filter_map(|(_, p)| Some(p.as_ref()?.clock));
        let reach = self.reach(without);
        all.filter(|c| *c <= reach).max().unwrap_or(0)
    }
    /// The latest clock that as many posts can have come to. One beyond it is wrong, or
    /// most posts are not here yet. One that is given up counts, whether it is here or not.
    fn reach(&self, without: &BTreeMap<PostId, String>) -> u64 {
        let gone = without.keys().filter(|id| !self.known.contains_key(id));
        (self.known.len() + gone.count()) as u64 + AHEAD
    }
    pub fn read(&mut self, folder: &Path) -> Result<Board> {
        root(folder)?;
        let (mut waits, mut wrong) = (Vec::new(), BTreeMap::new());
        let mut there = BTreeSet::new();
        let posts = inside(folder, POSTS)?;
        let recordings = inside(folder, MEDIA)?;
        for file in fs::read_dir(&posts)? {
            let name = file?.file_name();
            let Some(id) = name.to_str().and_then(PostId::read) else {
                continue;
            };
            if there.len() == MOST {
                return Err("there are too many posts in this folder".into());
            }
            there.insert(id);
        }
        self.known.retain(|id, _| there.contains(id));
        self.sizes.retain(|id, _| there.contains(id));
        let mut bytes = self.sizes.values().sum::<u64>();
        for id in &there {
            if !matches!(self.known.get(id), Some(Some(_))) {
                let path = posts.join(id.file());
                let long = size(&path).unwrap_or(0);
                let read = match bytes.saturating_add(long) > ALL {
                    true => Err("all posts together are too large".into()),
                    false => Post::read(&path, id),
                };
                if read.is_ok() {
                    bytes += long;
                    self.sizes.insert(id.clone(), long);
                }
                if let Err(e) = &read {
                    wrong.insert(id.clone(), e.to_string());
                }
                self.known.insert(id.clone(), read.ok().map(Arc::new));
            }
        }
        let mut board = self.settle(&wrong, &mut waits);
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
                match size(&recordings.join(&file)).is_ok_and(|n| n == media.bytes) {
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
    /// The posts that count, but for those that everybody goes on `without`. Also the first
    /// one of each author that is not here, and why it is waited for.
    fn whole(
        &self,
        without: &BTreeMap<PostId, String>,
        wrong: &BTreeMap<PostId, String>,
    ) -> (Vec<&Arc<Post>>, Vec<(PostId, String)>) {
        let reach = self.reach(without);
        // What lies behind a gap has to wait for what is missing.
        let mut next = BTreeMap::<&str, u64>::new();
        let mut clocks = BTreeMap::<&str, u64>::new();
        let (mut whole, mut held) = (Vec::new(), Vec::new());
        for (id, post) in &self.known {
            let next = next.entry(&id.author).or_insert(1);
            let this = |number| PostId {
                author: id.author.clone(),
                number,
            };
            while *next < id.number && without.contains_key(&this(*next)) {
                *next += 1;
            }
            // An author's clock only goes on.
            let last = clocks.get(&*id.author).copied().unwrap_or(0);
            let why = match post {
                _ if *next > id.number => continue,
                _ if *next < id.number => Some("it has not arrived yet"),
                _ if without.contains_key(id) => None,
                None => Some(wrong.get(id).map_or("it is not whole", String::as_str)),
                Some(post) if post.clock <= last => Some("it is damaged"),
                Some(post) if post.clock > reach => Some("it follows many posts that are not here"),
                Some(post) => {
                    clocks.insert(&id.author, post.clock);
                    whole.push(post);
                    None
                }
            };
            match why {
                None => *next += 1,
                Some(why) => {
                    held.push((this(*next), why.to_owned()));
                    *next = u64::MAX;
                }
            }
        }
        (whole, held)
    }
    /// Goes through all posts in the one order that everybody has.
    fn settle(&self, wrong: &BTreeMap<PostId, String>, waits: &mut Vec<String>) -> Board {
        let without = self.without();
        let (mut whole, held) = self.whole(&without, wrong);
        let mut board = Board {
            without,
            held,
            ..Default::default()
        };
        whole.sort_by_key(|p| (p.clock, &p.id));
        let all = whole.iter().map(|p| &p.id).collect::<BTreeSet<_>>();
        for post in &whole {
            let (id, author) = (&post.id, &post.id.author);
            board.people.insert(author.clone(), plain(&post.name, NAME));
            if let What::Say { text } = &post.what {
                let name = plain(&post.name, NAME);
                board.said.push((name, post.time, plain(text, TEXT)));
            }
            // One who says anything after that is back.
            board.left.remove(author);
            if matches!(post.what, What::Leave) {
                board.left.insert(author.clone());
                for own in board.tracks.values_mut() {
                    own.owner.take_if(|o| o == author);
                    own.asked.retain(|a| a != author);
                }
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
                    let lost = |b: &&PostId| board.without.contains_key(b);
                    let base = version.base.as_ref().filter(|b| !all.contains(b));
                    if let Some(base) = base.filter(|b| !lost(b)) {
                        let name = plain(&version.name, NAME);
                        waits.push(format!("{name}: it follows {}", base.file()));
                        continue;
                    }
                    // The first one of a track can be lost as well.
                    let first = base.is_some() && own.latest.is_none();
                    if mine && (version.base == own.latest || first) {
                        own.latest = Some(id.clone());
                        own.won.insert(id.clone());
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
    /// Its main lane, with both sides of a pair. Only that has a stake, as the others
    /// hold nothing but clips.
    fn main_lanes(&self, unit: &[usize]) -> Vec<usize> {
        let main = |i: &&usize| self.tracks[**i].take.is_none_or(|t| t.lane == 0);
        unit.iter().filter(main).copied().collect()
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
    /// None of these tracks is shared any more, and the session itself is not.
    pub fn leave_shared(&mut self) {
        self.set_member(None);
        self.tracks.iter_mut().for_each(|t| t.props.shared = None);
    }
    fn set_stake(&mut self, unit: &[usize], track: &str, base: Option<PostId>) -> Result<()> {
        let stake = Stake {
            track: track.into(),
            base,
            digest: self.unit_digest(unit)?,
        };
        for i in self.main_lanes(unit) {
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
        let first = unit.first().and_then(|&i| self.tracks.get(i));
        let first = first.ok_or("choose a track")?;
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
        // The others have the recordings under their hashes, so each clip says what it is
        // called here.
        let own = lone.tracks.clone();
        lone.name_as_listed();
        for (t, own) in lone.tracks.iter_mut().zip(&own) {
            let frozen = t.frozen.iter_mut().flat_map(|f| f.every_mut());
            let had = own.frozen.iter().flat_map(|f| f.every());
            let had = own.clips.iter().chain(had);
            for (c, had) in t.clips.iter_mut().chain(frozen).zip(had) {
                if had.props.name.is_none() && !c.media.as_os_str().is_empty() {
                    let name = plain(&c.listed_name(), 250);
                    c.props.name = Some(name).filter(|n| !n.is_empty());
                }
            }
        }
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
        let main = then.main_lanes(unit);
        let first = &then.tracks[*main.first().ok_or("choose a track")?];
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
    pub fn fetch_track(
        &self,
        project: &Path,
        version: &Version,
    ) -> std::result::Result<Vec<Track>, Refused> {
        let mut lone = self.clone();
        lone.loose.clear();
        lone.tracks.clone_from(&version.tracks);
        // A recording can be on its way still, or the drive away for a while.
        let known = self.fetch_shared(project, version);
        let known = known.map_err(|e| Refused::Later(e.to_string()))?;
        for (file, hash) in references(&mut lone) {
            if file.as_os_str().is_empty() {
                continue;
            }
            // Nothing but what came along can be named.
            let Some(sha256) = known.get(file) else {
                return Err(Refused::Never(format!("{} is damaged", version.name)));
            };
            *hash = Some(sha256.clone());
            *file = Path::new(LOADED).join(&*file);
        }
        Ok(lone.tracks)
    }
    fn fetch_shared(&self, project: &Path, version: &Version) -> Result<BTreeMap<PathBuf, String>> {
        let member = self.member().ok_or("this session is not shared")?;
        let folder = parent(project).join(LOADED);
        fs::create_dir_all(&folder)?;
        let mut known = BTreeMap::new();
        for media in &version.media {
            let name = media.file();
            let to = folder.join(&name);
            if !to.exists() {
                let from = inside(&member.folder, MEDIA)?.join(&name);
                size(&from)?;
                put(&folder, &name, |f| copied(&from, media, f))?;
            }
            copied(&to, media, &mut std::io::sink())?;
            known.insert(PathBuf::from(&name), media.sha256.clone());
        }
        Ok(known)
    }
    /// Puts what was fetched in the place of its tracks, all of it at once: a bus and
    /// what plays into it can only change their names together. What cannot be loaded is
    /// returned with the reason, and the rest is.
    pub fn load_tracks(&mut self, mut all: Vec<Arrived>) -> Vec<(PostId, Refused)> {
        let mut out = Vec::new();
        while !all.is_empty() {
            let mut next = self.clone();
            let mut wrong = None;
            for (n, one) in all.iter().enumerate() {
                if let Err(e) = next.replace_unit(self, one) {
                    wrong = Some((n, e));
                    break;
                }
            }
            let wrong = wrong.or_else(|| next.stranded(self, &all));
            if let Some((n, why)) = wrong {
                out.push((all.remove(n).id, why));
                continue;
            }
            match next.check_mix().and_then(|()| self.check_frozen(&next)) {
                Ok(()) => {
                    *self = next;
                    break;
                }
                Err(e) if all.len() == 1 => {
                    let one = all.remove(0);
                    let why = self.whose_fault(&one, &e.to_string());
                    out.push((one.id, why));
                }
                // One of them spoils it for the others.
                Err(_) => {
                    for one in std::mem::take(&mut all) {
                        out.extend(self.load_tracks(vec![one]));
                    }
                }
            }
        }
        out
    }
    /// Whether a post is broken in itself, or only does not fit this session as it is
    /// now. The first cannot even stand alone, with a bus for each that it names.
    fn whose_fault(&self, one: &Arrived, why: &str) -> Refused {
        let mut lone = blank(self.sample_rate);
        let alone = lone.place_unit(&[], one).and_then(|()| {
            let missing = |lone: &Self, names: BTreeSet<String>| {
                let known = |n: &String| lone.tracks.iter().any(|t| t.answers_to(n));
                names.into_iter().filter(|n| !known(n)).collect::<Vec<_>>()
            };
            let mut buses = BTreeSet::new();
            let mut keys = BTreeSet::new();
            for t in &lone.tracks {
                buses.extend(t.routing.output.clone());
                buses.extend(t.routing.sends.iter().map(|s| s.bus.clone()));
                keys.extend(t.inserts.iter().filter_map(|i| i.key.clone()));
            }
            let buses = missing(&lone, buses);
            lone.tracks.extend(buses.into_iter().map(Track::auxiliary));
            // A key can come from any track, also from one whose name no bus may have.
            for name in missing(&lone, keys) {
                let mut track = Track::auxiliary(name);
                track.routing.auxiliary = false;
                lone.tracks.push(track);
            }
            lone.check_mix()
        });
        match alone {
            Ok(()) => Refused::Later(why.to_owned()),
            Err(e) => Refused::Never(e.to_string()),
        }
    }
    /// The first of these that lacks a bus or a key input here, or that takes one from a
    /// track that has it now.
    fn stranded(&self, before: &Self, all: &[Arrived]) -> Option<(usize, Refused)> {
        let names = |doc: &Self| {
            let buses = doc.tracks.iter().filter(|t| t.routing.auxiliary);
            let buses = buses.map(|t| t.name.clone());
            let outputs = doc.outputs.iter().map(|o| o.name.clone());
            buses.chain(outputs).collect::<BTreeSet<_>>()
        };
        let own = names(self);
        let needs = |t: &Track| {
            let buses = t.routing.sends.iter().map(|s| &s.bus);
            let mut buses = buses.chain(&t.routing.output);
            let bus = buses.find(|b| !own.contains(*b));
            let keys = t.inserts.iter().filter_map(|i| i.key.as_ref());
            let known = |k: &&String| self.tracks.iter().any(|t| t.answers_to(k));
            bus.or_else(|| keys.into_iter().find(|k| !known(k)))
                .cloned()
        };
        for t in &self.tracks {
            let Some(name) = needs(t) else { continue };
            let track = t.props.shared.as_ref().map(|s| &s.track);
            let of = |one: &&Arrived| !one.apart && Some(&one.version.track) == track;
            let new = all.iter().position(|one| of(&one));
            let new = new.or_else(|| {
                let named = |a: &Track| t.name == format!("{} (posted)", a.name);
                let apart = |one: &Arrived| one.apart && one.tracks.iter().any(named);
                all.iter().position(apart)
            });
            // It is here and stays, so the one that had this name before has to wait.
            let had = || {
                let old = before.shared_tracks();
                all.iter().position(|one| {
                    let unit = old.get(&one.version.track).filter(|_| !one.apart);
                    let mut unit = unit.into_iter().flatten();
                    unit.any(|&i| before.tracks[i].name == name)
                })
            };
            if let Some(n) = new.or_else(had) {
                let why = format!("{} needs {name}, which is not here", t.name);
                return Some((n, Refused::Later(why)));
            }
        }
        None
    }
    /// One of them in the place of what was there `before`, without a look at the whole.
    fn replace_unit(&mut self, before: &Self, one: &Arrived) -> std::result::Result<(), Refused> {
        let version = &one.version;
        let find = |doc: &Self| doc.shared_tracks().remove(&version.track);
        let old = find(self).filter(|_| !one.apart).unwrap_or_default();
        if let Some(unit) = find(before).filter(|_| !one.apart) {
            let name = &before.tracks[unit[0]].name;
            let base = before.stake(&unit).and_then(|s| s.base.as_ref());
            if base != one.from.as_ref() || before.is_unposted(&unit) {
                let why = format!("{name} has changed here meanwhile, so it stays");
                return Err(Refused::Later(why));
            }
        } else if one.from.is_some() && !one.apart {
            let why = format!("{} was taken out here meanwhile", version.name);
            return Err(Refused::Later(why));
        }
        let ppq = self.ppq();
        let odd = |t: &Track| ppq.zip(t.midi.as_ref()).is_some_and(|(p, m)| p != m.ppq);
        if one.tracks.iter().any(odd) {
            let why = "it counts its ticks in another way than this session";
            return Err(Refused::Later(why.into()));
        }
        self.place_unit(&old, one)
            .map_err(|e| self.whose_fault(one, &e.to_string()))
    }
    fn place_unit(&mut self, old: &[usize], one: &Arrived) -> Result<()> {
        // A mono track without playlists is the main lane of one that has some.
        let place = |t: &Track| t.take.map_or((0, 0), |t| (t.lane, t.side));
        let had = old
            .iter()
            .map(|&i| self.tracks[i].clone())
            .collect::<Vec<_>>();
        let main = had.iter().find(|t| place(t).0 == 0);
        let groups = self.tracks.iter().filter_map(|t| t.take).map(|t| t.group);
        let free = groups.max().unwrap_or(0).checked_add(1);
        let free = free.ok_or("too many takes")?;
        let group = main.and_then(|t| t.take).map_or(free, |t| t.group);
        let mut stamp = self.free_stamp()?;
        let mut numbers = Numbers::new(self);
        let mut new = one.tracks.clone();
        for t in &mut new {
            let was = had.iter().find(|o| place(o) == place(t));
            let lane = place(t).0;
            if let Some(take) = &mut t.take {
                take.group = group;
            }
            t.restamp(&mut stamp)?;
            numbers.renew(&mut t.clips)?;
            t.props.mark = was.map_or_else(Mark::fresh, |w| w.props.mark);
            if let Some(was) = was {
                (t.origin, t.input) = (was.origin, was.input);
                t.props.listen.clone_from(&was.props.listen);
                t.props.input_only = was.props.input_only;
            }
            if let Some(main) = main {
                (t.props.within, t.props.hidden) = (main.props.within, main.props.hidden);
                if lane == 0 {
                    t.props.groups.clone_from(&main.props.groups);
                }
            }
            if let Some(midi) = &mut t.midi {
                midi.format = 1;
                let own = was.and_then(|w| w.midi.as_ref());
                let own = own.iter().flat_map(|m| m.events.iter());
                let own = own.filter(|e| tracks::conducts(e)).cloned();
                let own = own.collect::<Vec<_>>();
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
            if one.apart {
                t.name = format!("{} (posted)", t.name);
            }
        }
        if new.iter().any(|t| t.midi.is_some()) {
            let all = self.tracks.iter_mut().filter_map(|t| t.midi.as_mut());
            all.for_each(|m| m.format = 1);
        }
        for &i in old.iter().rev() {
            self.tracks.remove(i);
        }
        let at = old.first().copied().unwrap_or(self.tracks.len());
        let unit = (at..at + new.len()).collect::<Vec<_>>();
        self.tracks.splice(at..at, new);
        match one.apart {
            true => Ok(()),
            false => self.set_stake(&unit, &one.version.track, Some(one.id.clone())),
        }
    }
}
/// The whole of a recording, which has to be the one that was posted.
fn copied(from: &Path, media: &Media, to: &mut impl Write) -> Result<()> {
    if from.metadata()?.len() != media.bytes || assets::transfer(from, to)? != media.sha256 {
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
    size(&folder.join(media.file()))?;
    copied(&folder.join(media.file()), &media, &mut std::io::sink())?;
    Ok(media)
}

#[cfg(test)]
#[path = "shared_tests.rs"]
mod tests;
