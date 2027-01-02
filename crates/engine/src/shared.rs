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
/// Of posts that say what versions before this one do not know.
const LATER: u32 = 2;
const WITH_VIDEO: u32 = 3;
const WITH_LANES: u32 = 4;
/// What is not a track and is there once in a session, by the name it has for everybody.
pub const TEMPO: &str = "00000000000000000000000000000001";
pub const MARKERS: &str = "00000000000000000000000000000002";
pub const GROUPS: &str = "00000000000000000000000000000003";
pub const VIDEO: &str = "00000000000000000000000000000004";
pub(super) const MOVIES: &str = "Shared Video";
const MOVIE_TYPES: [&str; 4] = ["mov", "mp4", "m4v", "avi"];
pub const THINGS: [(&str, &str); 4] = [
    (TEMPO, "Tempo and meter"),
    (MARKERS, "Memory locations"),
    (GROUPS, "Groups"),
    (VIDEO, "Video"),
];
pub fn is_thing(track: &str) -> bool {
    THINGS.iter().any(|t| t.0 == track)
}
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
    /// Of what is shared and is no track.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub things: Vec<Stake>,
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
    /// What that said of its folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    within: Option<Within>,
}
/// Where a track is, as far as others can know of it. A post without any of these says
/// nothing of that.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Within {
    /// In no folder.
    Top,
    /// In a folder that is not shared.
    Unnamed,
    Folder(String),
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
    /// It is not asked for any more.
    Withdraw {
        track: String,
    },
    /// Something that only a later version of the program knows. It is never written.
    #[serde(skip)]
    Unknown {
        track: Option<String>,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    within: Option<Within>,
    /// The tempo that its places are from, and those that its homes are from.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    tempos: Vec<Arc<Tempo>>,
    /// It is one of `THINGS`, and has no tracks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    thing: Option<Thing>,
}
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
enum Thing {
    Video(Option<Box<Video>>),
    Tempo {
        song: Song,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        links: Vec<[u64; 2]>,
        bar_offset: i64,
    },
    Markers(Vec<Location>),
    Groups {
        groups: Vec<Group>,
        /// The shared tracks in each, and the masters that control one.
        members: BTreeMap<u8, BTreeSet<String>>,
        led: BTreeMap<String, u8>,
    },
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
    /// What is no track is taken over this, which the user saw, see `seen_digest`.
    pub over: Option<String>,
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
    /// Somebody has posted what this version of the program does not know. Nobody can say
    /// here what comes after that.
    pub unknown: bool,
}
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Board {
    pub people: BTreeMap<String, String>,
    pub tracks: BTreeMap<String, Standing>,
    /// Name, time and text.
    pub said: Vec<(String, u64, String)>,
    /// Takes that came to nothing: who, and of which track.
    pub refused: Vec<(PostId, String)>,
    /// Posts that this version of the program does not know, and who made them.
    pub unknown: Vec<(PostId, String)>,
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
            Self::Take { track, .. }
            | Self::Release { track }
            | Self::Request { track }
            | Self::Withdraw { track } => Some(track),
            Self::Unknown { track } => track.as_deref(),
            Self::Track(version) => Some(&version.track),
            Self::Join | Self::Say { .. } | Self::Without { .. } | Self::Leave => None,
        }
    }
}
impl What {
    /// Versions before this one say of the later format that they do not know it.
    fn format(&self) -> u32 {
        if self.track() == Some(VIDEO) {
            if let Self::Track(v) = self
                && let Some(Thing::Video(Some(video))) = &v.thing
                && !video.others.is_empty()
            {
                return WITH_LANES;
            }
            return WITH_VIDEO;
        }
        let new = match self {
            Self::Withdraw { .. } => true,
            Self::Track(v) => {
                let more = v.within.is_some() || !v.tempos.is_empty() || v.thing.is_some();
                more || v.tracks.iter().any(Track::is_around)
            }
            _ => false,
        };
        if new { LATER } else { FORMAT }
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
            id: PostId,
            name: String,
            clock: u64,
            time: u64,
            what: serde_json::Value,
        }
        if own.len() as u64 > LONGEST {
            return Err("it holds too much".into());
        }
        /// What is done, in all versions up to this one.
        const KNOWN: [&str; 9] = [
            "join", "take", "release", "request", "withdraw", "without", "leave", "track", "say",
        ];
        let post = match serde_json::from_slice::<Self>(own) {
            Ok(post) if (FORMAT..=WITH_LANES).contains(&post.format) => post,
            // It is whole. Who made it and when stays the same in later versions of the
            // program, and so does what it is about. Only those can do what is not known.
            other => {
                let head: Head = serde_json::from_slice(own)?;
                let what = head.what.as_object().filter(|o| o.len() == 1);
                let what = what.and_then(|o| o.iter().next());
                let name = what.map(|o| o.0.as_str()).or_else(|| head.what.as_str());
                let name = name.ok_or("it is damaged")?;
                if head.format <= WITH_LANES && (head.format < FORMAT || KNOWN.contains(&name)) {
                    return Err(match other {
                        Err(e) => format!("it is damaged: {e}").into(),
                        Ok(_) => "it was made by another version of Bro Tools".into(),
                    });
                }
                let own = what.map(|o| o.1);
                let track = own.and_then(|o| o.get("track")?.as_str());
                Self {
                    format: head.format,
                    id: head.id,
                    name: head.name,
                    clock: head.clock,
                    time: head.time,
                    what: What::Unknown {
                        track: track.map(Into::into),
                    },
                }
            }
        };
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
        if let Some(thing) = &version.thing {
            let known = THINGS[thing.place()].0 == version.track;
            let media = match thing {
                Thing::Video(video) => {
                    self.format == self.what.format() && version.movie_files(video.as_deref())
                }
                _ => version.media.is_empty(),
            };
            let alone = version.tracks.is_empty() && media;
            let within = version.within.is_none() && version.tempos.is_empty();
            return known && alone && within && thing.valid() && version.base.iter().all(id);
        }
        let within = !matches!(&version.within, Some(Within::Folder(f)) if !is_hex(f, 32));
        let tempos = version.tempos.len() <= 2 * LANES + 1;
        let count = (1..=LANES).contains(&version.tracks.len()) && version.media.len() <= FILES;
        let base = version.base.as_ref().is_none_or(id);
        let free = |t: &Track| t.props.vca.is_none_or(|v| v.group.is_none());
        let own = |t: &Track| {
            let props = &t.props;
            let bare = props.shared.is_none() && props.within.is_none() && props.groups.is_empty();
            let clips = t
                .clips
                .iter()
                .chain(t.frozen.iter().flat_map(|f| f.every()));
            let names = clips.filter_map(|c| c.props.name.as_ref());
            let names = names.chain([&t.name]).all(|n| n.len() <= 1_000);
            free(t) && bare && names && t.origin.is_none()
        };
        let lane = |t: &Track| t.take.map_or((0, 0), |t| (t.lane, t.side));
        let lanes = version.tracks.iter().map(lane).collect::<BTreeSet<_>>();
        // The lanes are of one track, and each is there once.
        let one = lanes.len() == version.tracks.len() && lanes.iter().any(|l| l.0 == 0);
        let media = version.media.iter().all(Media::valid);
        track
            && !is_thing(&version.track)
            && within
            && tempos
            && count
            && base
            && one
            && media
            && version.tracks.iter().all(own)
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
        Ok(Self {
            folder,
            id,
            name,
            things: vec![],
        })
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
                format: what.format(),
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
            if matches!(post.what, What::Unknown { .. }) {
                let name = plain(&post.name, NAME);
                board.unknown.push((id.clone(), name));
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
                What::Withdraw { .. } => own.asked.retain(|a| a != author),
                What::Unknown { .. } => own.unknown = true,
                What::Track(_) if own.unknown => {}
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
impl Version {
    /// Only names derived from the exact list of content digests are legal.
    fn movie_files(&self, video: Option<&Video>) -> bool {
        if self.media.len() > FILES
            || self.media.iter().any(|m| {
                !is_hex(&m.sha256, 64) || !MOVIE_TYPES.contains(&m.end.as_str()) || m.bytes == 0
            })
        {
            return false;
        }
        let listed = self
            .media
            .iter()
            .map(|m| std::ffi::OsString::from(m.file()))
            .collect::<BTreeSet<_>>();
        let used = video
            .into_iter()
            .flat_map(|v| v.shots().map(|s| s.media.as_os_str().to_owned()))
            .collect::<BTreeSet<_>>();
        listed.len() == self.media.len() && listed == used
    }
    /// Local paths for a fetched video track, including its original clip order.
    pub fn local_video(&self) -> Result<Option<Box<Video>>> {
        let Some(Thing::Video(video)) = &self.thing else {
            return Err("choose a video post".into());
        };
        if !self.movie_files(video.as_deref()) {
            return Err("invalid shared movie references".into());
        }
        let mut video = video.clone();
        if let Some(v) = &mut video {
            v.validate()?;
            for shot in v.shots_mut() {
                shot.media = Path::new(MOVIES).join(&shot.media);
            }
        }
        Ok(video)
    }

    /// A version before this one has posted it, and nobody can tell from which tempo its
    /// places are.
    pub fn lacks_tempo(&self) -> bool {
        let goes = |t: &Track| {
            let ticks = t.props.timebase == Some(Timebase::Ticks);
            t.frozen.is_none() && (t.midi.is_some() || ticks)
        };
        self.tempos.is_empty() && self.tracks.iter().any(goes)
    }
}
impl Board {
    /// Whether the track of this post has to be posted again before others can load it, as
    /// they share a tempo by now.
    pub fn is_dated(&self, id: &PostId) -> bool {
        self.tracks.contains_key(TEMPO) && self.version(id).is_some_and(Version::lacks_tempo)
    }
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

impl Thing {
    fn place(&self) -> usize {
        match self {
            Self::Tempo { .. } => 0,
            Self::Markers(_) => 1,
            Self::Groups { .. } => 2,
            Self::Video(_) => 3,
        }
    }
    /// There is nothing of it yet.
    fn is_plain(&self) -> bool {
        match self {
            Self::Tempo {
                song,
                bar_offset,
                links,
            } => {
                let plain = song.events.iter().all(tracks::defaults);
                links.is_empty() && plain && (song.start, *bar_offset) == (0, 0)
            }
            Self::Markers(all) => all.is_empty(),
            Self::Video(v) => v.is_none(),
            Self::Groups { groups, .. } => groups.is_empty(),
        }
    }
    fn valid(&self) -> bool {
        match self {
            Self::Tempo {
                song,
                bar_offset,
                links,
            } => {
                if !song.was.is_empty()
                    || song.validate().is_err()
                    || bar_offset.unsigned_abs() >= 1 << 32
                {
                    return false;
                }
                if links.is_empty() {
                    return true;
                }
                let mut check = blank(48_000);
                check.song = Some(Arc::new(song.clone()));
                check.grouping.tempo_links.clone_from(links);
                crate::midi::Score::compile(&check).is_ok()
            }
            Self::Markers(all) => Location::validate(all).is_ok(),
            Self::Video(v) => v
                .as_ref()
                .is_none_or(|v| v.name.len() <= 1000 && v.validate().is_ok()),
            Self::Groups {
                groups,
                members,
                led,
            } => {
                let all = Grouping {
                    groups: groups.clone(),
                    ..Default::default()
                };
                let known = |id: &u8| *id > 0 && groups.iter().any(|g| g.id == *id);
                let mut ids = members.values().flatten().chain(led.keys());
                all.validate().is_ok()
                    && members.keys().chain(led.values()).all(known)
                    && ids.all(|t| is_hex(t, 32))
            }
        }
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
    if let Some(folder) = &mut props.folder {
        (folder.id, folder.closed) = (1, false);
    }
    props.vca = props.vca.map(|_| Vca::default());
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
    /// The lanes of one shared track.
    fn shared_lanes(&self, track: &str) -> Option<Vec<usize>> {
        let own = |t: &Track| t.props.shared.as_ref().is_some_and(|s| s.track == track);
        Some(self.shared_unit(self.tracks.iter().position(own)?))
    }
    fn unit_digest(&self, unit: &[usize], now: &Tempo) -> Result<String> {
        let all = unit.iter().map(|&i| {
            let (track, tempos) = self.truly(i, now)?;
            Ok((bare(&track), tempos))
        });
        let all = all.collect::<Result<Vec<_>>>()?;
        // For others it is the same to be in no folder and in one they have not heard of.
        let place = match self.place_of(unit) {
            Within::Unnamed => Within::Top,
            place => place,
        };
        Ok(sha256(&serde_json::to_vec(&(all, place))?))
    }
    /// As versions before this one have noted it.
    fn old_digest(&self, unit: &[usize]) -> Result<String> {
        let all = unit.iter().map(|&i| bare(&self.tracks[i]));
        Ok(sha256(&serde_json::to_vec(&all.collect::<Vec<_>>())?))
    }
    fn place_of(&self, unit: &[usize]) -> Within {
        let Some(up) = unit.first().and_then(|&i| self.parent(i)) else {
            return Within::Top;
        };
        let stake = self.tracks[up].props.shared.as_ref();
        stake.map_or(Within::Unnamed, |s| Within::Folder(s.track.clone()))
    }
    /// These tracks as they are now, which others have or get with this post.
    fn stake_as(
        &self,
        unit: &[usize],
        track: &str,
        base: Option<PostId>,
        within: Option<Within>,
    ) -> Result<Stake> {
        Ok(Stake {
            track: track.into(),
            base,
            digest: self.unit_digest(unit, &self.tempo_now()?)?,
            within,
        })
    }
    pub fn thing_stake(&self, track: &str) -> Option<&Stake> {
        self.member()?.things.iter().find(|s| s.track == track)
    }
    /// The post that a shared track or thing was like last.
    pub fn base_of(&self, track: &str, unit: Option<&Vec<usize>>) -> Option<PostId> {
        let own = unit.and_then(|u| self.stake(u));
        own.or_else(|| self.thing_stake(track))?.base.clone()
    }
    fn thing(&self, track: &str) -> Option<Thing> {
        Some(match track {
            VIDEO => Thing::Video(self.video.clone()),
            TEMPO => {
                let mut song = self.gathered();
                song.was.clear();
                Thing::Tempo {
                    song,
                    links: self.grouping.tempo_links.clone(),
                    bar_offset: self.bar_offset,
                }
            }
            MARKERS => {
                let mut all = self.locations.clone();
                all.iter_mut().for_each(|l| *l.general = l.general.bare());
                Thing::Markers(all)
            }
            GROUPS => {
                let mut groups = self.grouping.groups.clone();
                // Which of them are on is a matter of each session.
                for group in &mut groups {
                    (group.edit_on, group.mix_on) = (false, false);
                }
                let (mut members, mut led) = (BTreeMap::<_, BTreeSet<_>>::new(), BTreeMap::new());
                for t in &self.tracks {
                    let Some(stake) = &t.props.shared else {
                        continue;
                    };
                    for id in &t.props.groups {
                        members.entry(*id).or_default().insert(stake.track.clone());
                    }
                    if let Some(group) = t.props.vca.and_then(|v| v.group) {
                        led.insert(stake.track.clone(), group);
                    }
                }
                Thing::Groups {
                    groups,
                    members,
                    led,
                }
            }
            _ => return None,
        })
    }
    /// The same with all that a load over it would take away, also from tracks that only
    /// this session has. It is never posted.
    pub fn seen_digest(&self, track: &str) -> Result<String> {
        let own = self.tracks.iter().enumerate();
        let own = own.filter(|(_, t)| track == GROUPS && t.props.shared.is_none());
        let own = own.map(|(i, t)| (i, &t.name, &t.props.groups, t.props.vca));
        let all = (self.thing(track), own.collect::<Vec<_>>());
        Ok(sha256(&serde_json::to_vec(&all)?))
    }
    fn thing_digest(&self, track: &str) -> Result<String> {
        Ok(sha256(&serde_json::to_vec(&self.thing(track))?))
    }
    /// Whether this is not as it was when it was posted or loaded last. One that there is
    /// nothing of has no changes.
    pub fn is_thing_unposted(&self, track: &str) -> bool {
        let now = self.thing_digest(track).ok();
        match self.thing_stake(track) {
            Some(stake) => now.as_ref() != Some(&stake.digest),
            None => self.thing(track).is_some_and(|t| !t.is_plain()),
        }
    }
    /// All that is not as it was when it was posted or loaded last, by the names they have
    /// for everybody.
    pub fn unposted(&self) -> BTreeSet<String> {
        let now = self.tempo_now();
        let all = self.shared_tracks().into_iter();
        let all = all.filter(|(_, unit)| match &now {
            Ok(now) => self.differs(unit, now),
            Err(_) => true,
        });
        let things = THINGS.iter().filter(|t| self.is_thing_unposted(t.0));
        let things = things.map(|t| t.0.to_owned());
        all.map(|(track, _)| track).chain(things).collect()
    }
    fn differs(&self, unit: &[usize], now: &Tempo) -> bool {
        let Some(stake) = self.stake(unit) else {
            return true;
        };
        let now = self.unit_digest(unit, now);
        now.ok().as_ref() != Some(&stake.digest)
    }
    /// Notes stakes of versions before this one anew, as long as the places are still those
    /// that they were noted with. For a session that was just opened.
    pub fn renew_stakes(&mut self) -> Result<()> {
        if self.member().is_none() {
            return Ok(());
        }
        let now = self.tempo_now()?;
        for unit in self.shared_tracks().into_values() {
            let Some(mut stake) = self.stake(&unit).cloned() else {
                continue;
            };
            // They did not say in which shared folder a track is, so that is news.
            let named = matches!(self.place_of(&unit), Within::Folder(_));
            if !named && stake.digest == self.old_digest(&unit)? {
                stake.digest = self.unit_digest(&unit, &now)?;
                self.set_stake(&unit, &stake);
            }
        }
        Ok(())
    }
    pub fn set_thing(&mut self, stake: Stake) -> Result<()> {
        let member = self.grouping.shared.as_mut();
        let member = member.ok_or("this session is not shared")?;
        member.things.retain(|s| s.track != stake.track);
        member.things.push(stake);
        Ok(())
    }
    /// Post clips and timing with one verified copy of every referenced movie.
    /// An absent track is an explicit removal, leaving previous media intact.
    pub fn post_video(
        &self,
        project: &Path,
        base: Option<PostId>,
        reader: &mut Reader,
    ) -> Result<Stake> {
        let member = self.member().ok_or("this session is not shared")?;
        let folder = inside(&member.folder, MEDIA)?;
        let mut video = self.video.clone();
        let mut media = BTreeMap::new();
        if let Some(track) = &mut video {
            track.validate()?;
            let mut seen = BTreeMap::<PathBuf, String>::new();
            for shot in track.shots_mut() {
                let file = video::movie_file(&shot.media, project);
                if let Some(name) = seen.get(&file) {
                    shot.media = name.into();
                    continue;
                }
                if seen.len() >= FILES {
                    return Err("too many movies to post".into());
                }
                let ext = file
                    .extension()
                    .and_then(|s| s.to_str())
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                if !MOVIE_TYPES.contains(&ext.as_str()) || size(&file)? == 0 {
                    return Err("choose a MOV, MP4, M4V or AVI movie".into());
                }
                let expected = shot
                    .media
                    .strip_prefix(MOVIES)
                    .ok()
                    .and_then(Path::file_stem)
                    .and_then(|s| s.to_str())
                    .filter(|s| is_hex(s, 64));
                let one = give_as(&file, expected, &folder, &ext)?;
                let name = one.file();
                shot.media = PathBuf::from(&name);
                seen.insert(file, name.clone());
                media.insert(name, one);
            }
        }
        let version = Version {
            track: VIDEO.into(),
            name: "Video".into(),
            base,
            tracks: vec![],
            media: media.into_values().collect(),
            within: None,
            tempos: vec![],
            thing: Some(Thing::Video(video)),
        };
        let id = member.send(reader, What::Track(Box::new(version)))?;
        self.thing_as(VIDEO, id)
    }
    /// Posts one of `THINGS`. `set_thing` does the rest on the session itself.
    pub fn post_thing(
        &self,
        track: &str,
        base: Option<PostId>,
        reader: &mut Reader,
    ) -> Result<Stake> {
        let member = self.member().ok_or("this session is not shared")?;
        if track == VIDEO {
            return Err("use post_video with the session path".into());
        }
        let name = THINGS.iter().find(|t| t.0 == track);
        let version = Version {
            track: track.into(),
            name: name.map_or("", |t| t.1).into(),
            base,
            tracks: vec![],
            media: vec![],
            within: None,
            tempos: vec![],
            thing: self.thing(track),
        };
        let id = member.send(reader, What::Track(Box::new(version)))?;
        self.thing_as(track, id)
    }
    fn thing_as(&self, track: &str, id: PostId) -> Result<Stake> {
        Ok(Stake {
            track: track.into(),
            base: Some(id),
            digest: self.thing_digest(track)?,
            within: None,
        })
    }
    pub fn stake(&self, unit: &[usize]) -> Option<&Stake> {
        let mut all = unit.iter().filter_map(|&i| self.tracks.get(i));
        all.find_map(|t| t.props.shared.as_deref())
    }
    /// Whether these tracks are not as they were when they were posted or loaded last.
    pub fn is_unposted(&self, unit: &[usize]) -> bool {
        self.tempo_now().is_ok_and(|now| self.differs(unit, &now))
    }
    /// None of these tracks is shared any more, and the session itself is not.
    pub fn leave_shared(&mut self) {
        self.set_member(None);
        self.tracks.iter_mut().for_each(|t| t.props.shared = None);
    }
    fn set_stake(&mut self, unit: &[usize], stake: &Stake) {
        for i in self.main_lanes(unit) {
            self.tracks[i].props.shared = Some(Box::new(stake.clone()));
        }
    }
    /// Copies the recordings of a track to the others and posts it. Over which post is
    /// up to whoever calls this. Takes its time, so it is for a thread of its own and
    /// for a copy of the session. `note_posted` does the rest on the session itself.
    pub fn post_track(
        &self,
        project: &Path,
        unit: &[usize],
        base: Option<PostId>,
        reader: &mut Reader,
    ) -> Result<Stake> {
        let member = self.member().ok_or("this session is not shared")?;
        let first = unit.first().and_then(|&i| self.tracks.get(i));
        let first = first.ok_or("choose a track")?;
        let mut lone = self.clone();
        let tracks = unit.iter().map(|&i| self.tidy_homes(i, bare));
        lone.tracks = tracks.collect::<Result<_>>()?;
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
        lone.tracks.iter_mut().try_for_each(Track::seal_homes)?;
        if media.len() > FILES || lone.tracks.len() > LANES {
            return Err(format!("{} holds too much to be posted", first.name).into());
        }
        let stake = self.stake(unit);
        let track = stake.map_or_else(fresh_id, |s| s.track.clone());
        // Once a post has said where the track is, all that follow it do.
        let said = stake.is_some_and(|s| s.within.is_some());
        let within = Some(self.place_of(unit)).filter(|w| said || *w != Within::Top);
        let version = Version {
            track: track.clone(),
            name: plain(&first.name, NAME),
            base,
            tracks: lone.tracks,
            media: media.into_values().collect(),
            within: within.clone(),
            tempos: self.tempos_of(unit)?,
            thing: None,
        };
        let id = member.send(reader, What::Track(Box::new(version)))?;
        self.stake_as(unit, &track, Some(id), within)
    }
    /// The tracks of `then` have been posted like this. What was edited since is not.
    pub fn note_posted(&mut self, then: &Self, unit: &[usize], stake: &Stake) -> Result<()> {
        let main = then.main_lanes(unit);
        let first = &then.tracks[*main.first().ok_or("choose a track")?];
        if let Some(i) = self.tracks.iter().position(|t| t.is(first)) {
            self.set_stake(&self.shared_unit(i), stake);
        }
        Ok(())
    }
    /// Copies the recordings of a post beside this session, and checks them. Also has the
    /// pool search what is stretched with another tempo. For a thread of its own.
    pub fn fetch_track(
        &self,
        project: &Path,
        version: &Version,
        pool: &mut MediaPool,
    ) -> std::result::Result<Vec<Track>, Refused> {
        let search = |doc: &Self, pool: &mut MediaPool| {
            let done = doc.prepare_stretch(project, pool, &Default::default());
            done.map_err(|e| Refused::Later(e.to_string()))
        };
        if version.thing.is_some() {
            if version.track == VIDEO {
                version
                    .local_video()
                    .map_err(|e| Refused::Never(e.to_string()))?;
                self.fetch_shared(project, version)
                    .map_err(|e| Refused::Later(e.to_string()))?;
            }
            if version.track == TEMPO {
                search(self, pool)?;
            }
            return Ok(vec![]);
        }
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
        search(&lone, pool)?;
        Ok(lone.tracks)
    }
    fn fetch_shared(&self, project: &Path, version: &Version) -> Result<BTreeMap<PathBuf, String>> {
        let member = self.member().ok_or("this session is not shared")?;
        let movie = version.track == VIDEO;
        let folder = parent(project).join(if movie { MOVIES } else { LOADED });
        fs::create_dir_all(&folder)?;
        if movie {
            inside(parent(project), MOVIES)?;
        }
        let mut known = BTreeMap::new();
        for media in &version.media {
            let name = media.file();
            let to = folder.join(&name);
            if !to.exists() {
                let from = inside(&member.folder, MEDIA)?.join(&name);
                size(&from)?;
                put(&folder, &name, |f| copied(&from, media, f))?;
            }
            if movie {
                size(&to)?;
            }
            copied(&to, media, &mut std::io::sink())?;
            known.insert(PathBuf::from(&name), media.sha256.clone());
        }
        Ok(known)
    }
    /// Puts what was fetched in the place of its tracks, all of it at once: a bus and
    /// what plays into it can only change their names together. What cannot be loaded is
    /// returned with the reason, and the rest is.
    pub fn load_tracks(
        &mut self,
        mut all: Vec<Arrived>,
        project: &Path,
        pool: &mut MediaPool,
    ) -> Vec<(PostId, Refused)> {
        let mut out = Vec::new();
        while !all.is_empty() {
            let mut next = self.clone();
            let mut wrong = None;
            for (n, one) in all.iter().enumerate() {
                if let Err(e) = next.replace_unit(self, one, (project, pool)) {
                    wrong = Some((n, e));
                    break;
                }
            }
            let wrong = wrong.or_else(|| next.seat(&all));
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
                    let why = self.whose_fault(&one, &e.to_string(), (project, pool));
                    out.push((one.id, why));
                }
                // One of them spoils it for the others.
                Err(_) => {
                    for one in std::mem::take(&mut all) {
                        out.extend(self.load_tracks(vec![one], project, pool));
                    }
                }
            }
        }
        out
    }
    /// Puts tracks into their folders and groups, once all that came is there.
    fn seat(&mut self, all: &[Arrived]) -> Option<(usize, Refused)> {
        let here = self.shared_tracks();
        for (n, one) in all.iter().enumerate().filter(|(_, one)| !one.apart) {
            let (Some(within), Some(unit)) = (&one.version.within, here.get(&one.version.track))
            else {
                continue;
            };
            let folder = |i: usize| self.tracks[i].props.folder.map(|f| f.id);
            let up = match within {
                Within::Folder(name) => {
                    let Some(up) = here.get(name).and_then(|u| folder(*u.first()?)) else {
                        let name = &one.version.name;
                        let why = format!("{name} is in a folder that is not here yet");
                        return Some((n, Refused::Later(why)));
                    };
                    Some(up)
                }
                // A folder that only this session has is no matter of the others.
                Within::Top | Within::Unnamed => {
                    let own = self.parent(unit[0]);
                    let own = own.filter(|&p| self.tracks[p].props.shared.is_none());
                    own.and_then(folder)
                }
            };
            unit.iter().for_each(|&i| self.tracks[i].props.within = up);
        }
        for (n, one) in all.iter().enumerate() {
            if let Some(Thing::Groups {
                groups,
                members,
                led,
            }) = &one.version.thing
            {
                let known = groups.iter().map(|g| g.id).collect::<BTreeSet<_>>();
                for t in &mut self.tracks {
                    t.props.groups.retain(|g| known.contains(g));
                    if let Some(vca) = &mut t.props.vca {
                        vca.group = vca.group.filter(|g| known.contains(g));
                    }
                }
                for (track, unit) in &here {
                    for i in self.main_lanes(unit) {
                        let own = members.iter().filter(|m| m.1.contains(track));
                        let props = &mut self.tracks[i].props;
                        props.groups = own.map(|m| *m.0).collect();
                        if let Some(vca) = &mut props.vca {
                            vca.group = led.get(track).copied();
                        }
                    }
                }
                let old = std::mem::take(&mut self.grouping.groups);
                self.grouping.groups.clone_from(groups);
                for group in &mut self.grouping.groups {
                    let was = old.iter().find(|g| g.id == group.id);
                    let on = was.map_or((true, true), |g| (g.edit_on, g.mix_on));
                    (group.edit_on, group.mix_on) = (group.edit && on.0, group.mix && on.1);
                }
                // All that it names has to be there and to take its part.
                if self.thing(GROUPS) != one.version.thing {
                    let why = "a group has a track that is not here yet, or not as a master";
                    return Some((n, Refused::Later(why.into())));
                }
            }
        }
        if all.iter().any(|one| one.version.within.is_some()) {
            self.arrange();
        }
        // Only now they are as they were posted.
        let here = self.shared_tracks();
        for (n, one) in all.iter().enumerate() {
            let (track, id) = (&one.version.track, one.id.clone());
            let noted = match (one.version.thing.is_some(), here.get(track)) {
                (true, _) => self.thing_as(track, id).and_then(|s| self.set_thing(s)),
                (_, Some(unit)) if !one.apart => {
                    let within = self.stake(unit).and_then(|s| s.within.clone());
                    let stake = self.stake_as(unit, track, Some(id), within);
                    stake.map(|s| self.set_stake(unit, &s))
                }
                _ => Ok(()),
            };
            if let Err(e) = noted {
                return Some((n, Refused::Later(e.to_string())));
            }
        }
        None
    }
    /// Whether groups that came would take something from tracks that only this session has.
    pub fn groups_take(&self, version: &Version) -> bool {
        let Some(Thing::Groups { groups, .. }) = &version.thing else {
            return false;
        };
        let own = self.tracks.iter().filter(|t| t.props.shared.is_none());
        let own = own.flat_map(|t| {
            let led = t.props.vca.and_then(|v| v.group);
            t.props.groups.iter().copied().chain(led)
        });
        let now = self.thing(GROUPS);
        let Some(Thing::Groups { groups: now, .. }) = &now else {
            return false;
        };
        let find = |all: &[Group], id| all.iter().find(|g| g.id == id).cloned();
        own.into_iter().any(|id| find(groups, id) != find(now, id))
    }
    /// What is no track, in the place of what was there `before`. The user can have asked
    /// for it `over` what was seen here, and over nothing else.
    fn replace_thing(
        &mut self,
        before: &Self,
        one: &Arrived,
        thing: &Thing,
    ) -> std::result::Result<(), Refused> {
        let track = &one.version.track;
        let base = before.base_of(track, None);
        let same = base == one.from
            && match &one.over {
                Some(over) => before.seen_digest(track).ok().as_ref() == Some(over),
                None => !before.is_thing_unposted(track) && !before.groups_take(&one.version),
            };
        if !same {
            let name = &one.version.name;
            let why = format!("{name} has changed here meanwhile, so it stays. Look at it again");
            return Err(Refused::Later(why));
        }
        match thing {
            Thing::Tempo {
                song,
                bar_offset,
                links,
            } => {
                if let Err(e) = self.require_conductor() {
                    return Err(Refused::Later(e.to_string()));
                }
                let odd = |t: &Track| t.midi.as_ref().is_some_and(|m| m.ppq != song.ppq);
                if self.tracks.iter().any(odd) {
                    let why = "it counts its ticks in another way than this session";
                    return Err(Refused::Later(why.into()));
                }
                let mut song = song.clone();
                song.was = self.gathered().was;
                self.bar_offset = *bar_offset;
                self.grouping.tempo_links.clone_from(links);
                let put = self.put_song(song);
                put.map_err(|e| Refused::Never(e.to_string()))
            }
            Thing::Markers(all) => {
                let mut old = std::mem::replace(&mut self.locations, all.clone());
                for place in &mut self.locations {
                    // What it says about this session alone stays here.
                    let own = old.iter_mut().find(|l| l.number == place.number);
                    let own = own
                        .map(|l| std::mem::take(&mut *l.general))
                        .unwrap_or_default();
                    let new = place.general.bare();
                    *place.general = General {
                        timeless: new.timeless,
                        zoom: new.zoom,
                        rolls: new.rolls,
                        ..own
                    };
                }
                Ok(())
            }
            // These wait for the tracks that come along.
            Thing::Video(_) => {
                self.video = one
                    .version
                    .local_video()
                    .map_err(|e| Refused::Never(e.to_string()))?;
                Ok(())
            }
            Thing::Groups { .. } => Ok(()),
        }
    }
    /// Whether a post is broken in itself, or only does not fit this session as it is
    /// now. The first cannot even stand alone, with a bus for each that it names.
    fn whose_fault(&self, one: &Arrived, why: &str, media: (&Path, &mut MediaPool)) -> Refused {
        let mut lone = blank(self.sample_rate);
        let alone = lone.place_unit(&[], one, media).and_then(|()| {
            let missing = |lone: &Self, names: BTreeSet<String>| {
                let known = |n: &String| lone.tracks.iter().any(|t| t.answers_to(n));
                names.into_iter().filter(|n| !known(n)).collect::<Vec<_>>()
            };
            let mut buses = BTreeSet::new();
            let mut keys = BTreeSet::new();
            for t in &lone.tracks {
                buses.extend(t.routing.output.clone());
                buses.extend(
                    t.routing
                        .master
                        .iter()
                        .filter_map(|m| m.path.bus().cloned()),
                );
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
            let path = t.routing.master.iter().filter_map(|m| m.path.bus());
            let mut buses = buses.chain(&t.routing.output).chain(path);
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
    fn replace_unit(
        &mut self,
        before: &Self,
        one: &Arrived,
        (project, pool): (&Path, &mut MediaPool),
    ) -> std::result::Result<(), Refused> {
        let version = &one.version;
        if let Some(thing) = &version.thing {
            return self.replace_thing(before, one, thing);
        }
        let find = |doc: &Self| doc.shared_lanes(&version.track);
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
        self.place_unit(&old, one, (project, pool))
            .map_err(|e| self.whose_fault(one, &e.to_string(), (project, pool)))
    }
    fn place_unit(
        &mut self,
        old: &[usize],
        one: &Arrived,
        media: (&Path, &mut MediaPool),
    ) -> Result<()> {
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
        if !one
            .version
            .tempos
            .iter()
            .all(|t| t.is_sound(self.sample_rate))
        {
            return Err("its tempo makes no sense".into());
        }
        self.bring(&mut new, &one.version.tempos, media)?;
        for t in &mut new {
            let was = had.iter().find(|o| place(o) == place(t));
            let lane = place(t).0;
            if let Some(take) = &mut t.take {
                take.group = group;
            }
            t.restamp(&mut stamp)?;
            let mut homes = t.take_homes(|_| true)?;
            numbers.renew(&mut t.clips)?;
            for home in &mut homes {
                Numbers::repeat(&t.clips, &mut home.track.clips);
            }
            t.props.mark = was.map_or_else(Mark::fresh, |w| w.props.mark);
            if let Some(was) = was {
                (t.origin, t.input) = (was.origin, was.input);
                t.props.listen.clone_from(&was.props.listen);
                t.props.input_only = was.props.input_only;
            }
            if let Some(folder) = &mut t.props.folder {
                let was = main.and_then(|m| m.props.folder);
                (folder.id, folder.closed) = match was {
                    Some(was) => (was.id, was.closed),
                    None => (self.free_folder()?, false),
                };
            }
            if let (Some(vca), Some(main)) = (&mut t.props.vca, main) {
                vca.group = main.props.vca.and_then(|v| v.group);
            }
            if let Some(main) = main {
                (t.props.within, t.props.hidden) = (main.props.within, main.props.hidden);
                if lane == 0 {
                    t.props.groups.clone_from(&main.props.groups);
                }
            }
            let own = was.and_then(|w| w.midi.as_ref());
            let own = own.iter().flat_map(|m| m.events.iter());
            let own = own.filter(|e| tracks::conducts(e)).cloned();
            let own = own.collect::<Vec<_>>();
            for t in std::iter::once(&mut *t).chain(homes.iter_mut().map(|h| &mut h.track)) {
                let Some(midi) = &mut t.midi else { continue };
                midi.format = 1;
                if !own.is_empty() {
                    let mut events = midi.events.to_vec();
                    let end = events.pop().ok_or("this post is damaged")?;
                    events.extend(own.iter().cloned());
                    events.sort_by_key(|e| e.tick);
                    let tick = events.last().map_or(0, |e| e.tick).max(end.tick);
                    events.push(midi::Event { tick, ..end });
                    midi.events = Arc::new(events);
                }
            }
            t.give_homes(homes)?;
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
        if !one.apart {
            // `seat` says what it is like, once all that came is in its place.
            let was = main.and_then(|m| m.props.shared.as_ref());
            let was = was.and_then(|s| s.within.clone());
            let stake = Stake {
                track: one.version.track.clone(),
                base: Some(one.id.clone()),
                digest: String::new(),
                within: one.version.within.clone().or(was),
            };
            self.set_stake(&unit, &stake);
        }
        Ok(())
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
    give_as(from, known, folder, end)
}
fn give_as(from: &Path, known: Option<&str>, folder: &Path, end: &str) -> Result<Media> {
    let sha256 = file_sha256(from)?;
    if known.is_some_and(|k| k != sha256) {
        return Err(format!("{} is not the recording it was", from.display()).into());
    }
    let media = Media {
        sha256,
        end: end.to_owned(),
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
